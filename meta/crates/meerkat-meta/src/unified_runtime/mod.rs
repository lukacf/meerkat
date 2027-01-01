//! Unified runtime — combines mob lifecycle, module management, and operational subsystems.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use futures::stream::{BoxStream, SelectAll, StreamExt};
use meerkat_core::comms::EventStream;
use meerkat_core::event::{AgentEvent, agent_event_type};
use meerkat_mob::{
    AgentIdentity, AgentRuntimeId, AttributedEvent, FenceToken, MobError, MobHandle, MobId,
    MobMemberStatus, MobState, ProfileName, SpawnMemberSpec,
};
use serde_json::json;
use tokio::sync::Notify;
use tokio::sync::mpsc::{Receiver, Sender};
use tokio::task::JoinHandle;

pub(crate) use self::console_events::ConsoleEventStore;
/// The stored-host fixture of the rows for mobs that are not loaded, for the
/// rows of the doors that serve such mobs.
#[cfg(test)]
#[allow(unused_imports)]
pub(crate) use self::mob_entries::lazy_start_tests::{Known, StoredHost, asleep, known};
#[allow(unused_imports)]
pub(crate) use self::mob_entries::{
    DestroyedMobMemory, HostedMobListing, HostedMobPhase, OtherMobsServed,
};
#[allow(unused_imports)]
pub(crate) use self::mob_entry::{
    IdentityRequestServices, MobEntryRef, MobResolveError, MobResolver, ResolvedMob,
};
use self::mob_events::MobEventsStore;
#[allow(unused_imports)]
pub(crate) use self::mob_identity_plane::{
    ComposedMobIdentity, HostMobIdentityComposer, IdentityPlaneStanding, MobIdentityNotComposed,
};
use crate::console_aggregator::{ConsoleLogStore, InMemoryConsoleLogStore};
use crate::mob_handle_runtime::{MobBootstrapSpec, MobRuntime, MobRuntimeError};
use crate::runtime::{
    InMemoryMetadataStore, MetaRuntimeHandle, MetadataScope, PersistentMetadataStore,
    RuntimeMetadataTable, RuntimeOptions, start_meta_runtime_with_options,
};
use crate::types::{
    AgentDiscoverySpec, EventEnvelope, MetaConfig, MobStructuralEventEnvelope, UnifiedEvent,
};

mod bootstrap_completion;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod bootstrap_completion_tests;
pub mod builder;
pub mod continuity_mirror;
pub mod continuity_mirror_bigquery;
#[cfg(test)]
#[cfg(any(
    not(feature = "unit-split"),
    feature = "unit-part-1",
    feature = "unit-voice"
))]
pub(crate) mod default_mob_methods_tests;
/// Completes an application from a held identity bootstrap's held members,
/// with the pass's [`crate::identity_first::HeldCompletion`]; see
/// [`UnifiedRuntime::bootstrap_installed_identity_first_context_held_until`].
pub type HeldIdentityCompletion = Box<
    dyn FnOnce(
            Vec<crate::identity_first::HeldIdentityMember>,
            crate::identity_first::HeldCompletion,
        ) -> futures::future::BoxFuture<'static, Result<(), String>>
        + Send,
>;

pub(crate) mod console_events;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod console_log_retention_tests;
pub mod cross_mob;
mod cross_mob_routes;
pub mod edge_reconcile;
pub mod edge_types;
pub mod event_log;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod held_identity_add_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod held_identity_race_tests;
#[cfg(test)]
pub(crate) mod held_identity_test_support;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
mod hosted_delivery_identity_tests;
pub mod http;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod identity_install_phase_tests;
pub(crate) mod implicit_delegate_retirement;
pub mod in_flight_drain;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
pub(crate) mod in_flight_drain_tests;
pub mod lifecycle;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
mod lifecycle_effect_restart_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod lifecycle_projection_off_tests;
pub mod live_compose;
#[cfg(all(test, feature = "openai-live"))]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod live_raw_session_tests;
pub(crate) mod member_kickoff_frame;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod member_kickoff_frame_tests;
pub mod memory_event_log;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
mod memory_event_log_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod mob_ask_user_tests;
mod mob_console_log;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
mod mob_console_log_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod mob_door_access_tests;
mod mob_entries;
#[cfg(test)]
mod mob_entries_tests;
mod mob_entry;
pub mod mob_events;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod mob_identity_family_tests;
mod mob_identity_plane;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-3"))]
mod mob_identity_plane_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod mob_memory_engines_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod mob_memory_firewall_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod mob_memory_launch_admission_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod mob_memory_own_memory_only_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
pub(crate) mod mob_memory_release_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod mob_memory_tests;
pub mod mob_ops;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod mob_schedules_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
pub(crate) mod mob_set_reads_tests;
pub(crate) mod mob_stop;
mod mob_topology;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod mob_topology_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod mob_topology_unload_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod mob_workgraph_tests;
pub mod module_ops;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod retired_member_hook_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod second_mob_member_guards_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod shutdown_settlement_tests;
pub mod types;
mod work_order_carrier;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod work_order_console_door_tests;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod work_order_door_tests;
pub(crate) mod work_order_exchange_host;
#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-2"))]
mod work_register_host_tests;

pub use crate::identity_first::{IdentityBootstrapMode, MemberRestore};
pub use bootstrap_completion::{
    BootstrapCompletionRefused, BootstrapCompletionUnavailable, RuntimeBootstrapCompleted,
};
pub use builder::UnifiedRuntimeBuilder;
pub use edge_types::{
    DesiredPeerEdge, DesiredPeerEdgeError, Discovery, EdgeDiscovery, EdgeReconcileFailure,
    PreSpawnContext, PreSpawnHook,
};
pub use event_log::{
    EventLogConfig, EventLogError, EventLogStore, EventQuery, EventQueryOptions, NullEventLogStore,
    PersistedEvent,
};
pub use http::DEFAULT_REFERENCE_APP_MAX_CONCURRENT_REQUESTS;
pub use in_flight_drain::{InFlightDrainOutcome, InFlightDrainReport};
pub use memory_event_log::{
    EventLogCursorRefusal, EventLogCursorRefusalKind, EventLogRetention, MemoryEventLogStore,
};
pub use mob_ops::MemberTurnAdmission;
pub use mob_stop::{MOB_STOP_FLOW_SETTLE_BUDGET, MobStopFlowRunsUnsettled};
pub use types::{
    CompactionPreservedHistoryFit, ErrorEvent, IdentityAuthorityReleaseOutcome,
    McpCloseUnsettledClass, MemberMcpSettlement, MemberMcpUnsettled, MobStopOutcome,
    MobTerminalShutdownOutcome, RediscoverReport, ShutdownDrainReport,
    UnifiedRuntimeBootstrapError, UnifiedRuntimeBuilderError, UnifiedRuntimeBuilderField,
    UnifiedRuntimeError, UnifiedRuntimeReconcileEdgesReport, UnifiedRuntimeReconcileError,
    UnifiedRuntimeReconcileReport, UnifiedRuntimeReconcileRoutingReport, UnifiedRuntimeRunReport,
    UnifiedRuntimeShutdownReport,
};

/// Called after members are spawned. Receives the list of spawned member IDs.
pub type PostSpawnHook =
    Arc<dyn Fn(Vec<String>) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// Called after reconcile completes. Receives the reconcile report.
pub type PostReconcileHook = Arc<
    dyn Fn(UnifiedRuntimeReconcileReport) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync,
>;

/// Called when a runtime operation fails. Fire-and-forget — the hook's
/// result is not checked and a failing hook cannot break the runtime.
pub type ErrorHook =
    Arc<dyn Fn(ErrorEvent) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;

/// Late-bound shared error hook slot (the same pattern as the identity
/// authority and `gateway_peer_keys`): gateways install the hook via
/// [`UnifiedRuntime::set_error_hook`] AFTER construction, while runtime-owned
/// background tasks that must fire it (the actor-loop probe) start AT
/// construction. Tasks hold the slot and read the hook at fire time.
type SharedErrorHook = Arc<std::sync::RwLock<Option<ErrorHook>>>;

fn current_error_hook(slot: &SharedErrorHook) -> Option<ErrorHook> {
    slot.read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// The default sink every [`ErrorEvent`] passes through, whether or not a
/// host registered an [`ErrorHook`].
///
/// A paging channel that discards when nobody wired it is indistinguishable
/// from a healthy fleet. A host with zero `on_error` call sites used to get
/// silence for every operational failure meta detected — 136 compaction
/// rejections in one observed fleet, found only by reading a console table
/// by hand. Logging here costs a wired host nothing (the hook still fires,
/// exactly once) and gives an unwired one somewhere an operator or a
/// log-shipper can see the event.
///
/// Emitted with the typed event (`Debug`, so the variant name and its fields
/// both land) rather than only the `Display` rendering, and synchronously on
/// the caller's thread so the record is not stranded on a detached task.
pub(crate) fn log_error_event(event: &ErrorEvent, hook_registered: bool) {
    // `ActorLoopRecovered` is the one variant that reports a failure ENDING.
    // Logging a recovery at ERROR would make the level a lie and would put a
    // second scary line in the log for every stall that resolved fine.
    if matches!(
        event,
        ErrorEvent::ActorLoopRecovered { .. }
            | ErrorEvent::MobAnnouncementEscalationResolved { .. }
    ) {
        tracing::info!(
            error_event = ?event,
            hook_registered,
            "meta runtime error event resolved: {event}"
        );
    } else {
        tracing::error!(
            error_event = ?event,
            hook_registered,
            "meta runtime error event: {event}"
        );
    }
    if !hook_registered {
        warn_error_hook_absent_once();
    }
}

/// State the missing-hook condition plainly: nobody is listening, and here is
/// where to fix it. Emitted at build time by `UnifiedRuntimeBuilder::build`
/// for hosts that never called `on_error`, and once per process from the fire
/// path for hosts that bootstrap directly and install the hook afterwards.
pub(crate) fn emit_error_hook_absent_notice() {
    tracing::warn!(
        "no error hook is registered, so runtime error events reach logs only; \
         register one with UnifiedRuntimeBuilder::on_error (or \
         UnifiedRuntime::set_error_hook) to route them to paging"
    );
}

/// The fire-path guard for the notice: the condition is per-process, and
/// repeating it on every event would bury the events themselves.
fn warn_error_hook_absent_once() {
    static NOTICED: std::sync::Once = std::sync::Once::new();
    NOTICED.call_once(emit_error_hook_absent_notice);
}

/// Fire an error event on the hook currently installed in `slot`, if any.
/// Truly fire-and-forget — spawns a detached task so slow hooks (HTTP to
/// Slack, PagerDuty) never block the caller.
///
/// The event reaches [`log_error_event`] either way: an unregistered hook
/// must not be the difference between an operator seeing a failure and not.
fn fire_error_hook(slot: &SharedErrorHook, event: ErrorEvent) {
    let hook = current_error_hook(slot);
    log_error_event(&event, hook.is_some());
    if let Some(hook) = hook {
        tokio::spawn(async move {
            let () = hook(event).await;
        });
    }
}

pub(crate) const ROSTER_ROUTE_PREFIX: &str = "mob.member.";
const ROSTER_ROUTE_CHANNEL: &str = "notification";
const ROSTER_ROUTE_SINK: &str = "mob_member";
const ROSTER_ROUTE_TARGET_MODULE: &str = "delivery";

const DEFAULT_DRAIN_TIMEOUT: Duration = Duration::from_secs(30);

/// Map an [`AgentDiscoverySpec`] to a [`SpawnMemberSpec`] for spawning.
///
/// `additional_instructions` maps directly to `SpawnMemberSpec.additional_instructions`,
/// which flows through Meerkat's build pipeline to `AgentBuildConfig.additional_instructions`.
pub fn discovery_spec_to_spawn_spec(spec: &AgentDiscoverySpec) -> SpawnMemberSpec {
    let resume_session_id = spec
        .resume_session_id
        .as_deref()
        .and_then(|s| meerkat_core::types::SessionId::parse(s).ok());
    let additional_instructions = if spec.additional_instructions.is_empty() {
        None
    } else {
        Some(spec.additional_instructions.clone())
    };
    let mut spawn = SpawnMemberSpec::new(
        meerkat_mob::ProfileName::from(spec.profile.as_str()),
        // The spec stays in the public alias space: the hook-aware
        // `UnifiedRuntime::spawn`/`spawn_many` own the encode to the
        // comms-safe roster id (meerkat 0.7 MemberCommsName), and the encode
        // is deliberately not idempotent (`mk--` is a reserved marker), so
        // encoding here too would double-encode `:`-bearing identities.
        meerkat_mob::ids::AgentIdentity::from(spec.meerkat_id.as_str()),
    );
    if let Some(context) = spec.context.clone() {
        spawn = spawn.with_context(context);
    }
    if let Some(labels) = spec.labels.clone() {
        spawn = spawn.with_labels(labels);
    }
    if let Some(sid) = resume_session_id {
        spawn = spawn.with_resume_bridge_session_id(sid);
    }
    if let Some(instructions) = additional_instructions {
        spawn = spawn.with_additional_instructions(instructions);
    }
    spawn
}

/// A startup phase of [`UnifiedRuntime::install_and_bootstrap_identity_first_context`]
/// or [`UnifiedRuntime::activate_without_identity_context`], reported to the
/// installed [`UnifiedRuntimeBootstrapPhaseObserver`] as the phase begins.
///
/// Hosts use it to report startup progress (the stdio gateway forwards it as
/// `meta/init_progress`); it never changes what bootstrap does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum UnifiedRuntimeBootstrapPhase {
    /// The step before the mob is lifted. Nothing is registered or published
    /// there any more: Core asks the mob's member build preparer before each
    /// member it builds. The phase and its name are kept for the
    /// init-progress wire.
    RegisterPersistedOwners,
    /// Lifting the prepared mob and reconciling bootstrap edges.
    Activate,
    /// Applying the initial identity roster (eager restore embodies members).
    RestoreRoster,
    /// Bootstrap failed and the runtime is shutting down, which can await
    /// external cleanup before the error is returned.
    FailureCleanup,
}

/// Receives [`UnifiedRuntimeBootstrapPhase`] transitions. Called inline on
/// the bootstrap task, so it must not block.
pub type UnifiedRuntimeBootstrapPhaseObserver =
    Arc<dyn Fn(UnifiedRuntimeBootstrapPhase) + Send + Sync>;

/// The public lifecycle owner of a composition.
///
/// It holds the mob's public owner (the owning [`MobRuntime`], whose handle
/// carries the native public-owner token) and the runtime state
/// ([`UnifiedRuntimeCore`], reached through `Deref`). The state's own mob
/// tasks, routers, tool state and back-edges hold non-owning observers, so
/// only this value, the handles and runtimes exported from it, and the
/// clones its holders take keep the mob publicly owned. The composition's
/// own identity runtime and session bridge are non-owning back-edges; their
/// exports (`identity_runtime()`, `identity_first_context()`,
/// `session_bridge()`) are separate views that carry the public owner, and a
/// tracked identity foreground operation owns the mob for its whole life.
///
/// Dropping the last public owner without [`UnifiedRuntime::shutdown`] hands
/// the runtime state to a retained teardown (see `RetainedTeardown`); the
/// native lifecycle owner decides atomically whether the mob is idle and
/// closes its admission, and only then does the existing awaited shutdown
/// run. A composition with entered work keeps its lifetime.
pub struct UnifiedRuntime {
    core: Arc<dyn RuntimeState>,
    public_owner: Option<MobRuntime>,
    /// False for the retained teardown's own view and for a value whose
    /// state was moved into a rebuilt runtime: neither hands anything over.
    hand_over_on_drop: bool,
}

// A live owner and its retained teardown share the same allocation. Check
// the state graph's Send and Sync bounds here, once, instead of asking every
// future borrowing a runtime to walk all the way through the mob graph.
trait RuntimeState: Send + Sync {
    fn state(&self) -> &UnifiedRuntimeCore;
    fn state_mut(&mut self) -> &mut UnifiedRuntimeCore;
    fn into_unique(self: Arc<Self>) -> Option<UnifiedRuntimeCore>;
}

impl RuntimeState for UnifiedRuntimeCore {
    fn state(&self) -> &UnifiedRuntimeCore {
        self
    }

    fn state_mut(&mut self) -> &mut UnifiedRuntimeCore {
        self
    }

    fn into_unique(self: Arc<Self>) -> Option<UnifiedRuntimeCore> {
        Arc::try_unwrap(self).ok()
    }
}

/// The runtime state of a [`UnifiedRuntime`]. Not constructed or held on its
/// own outside this module; it is public only as the `Deref` target.
///
/// It holds what is one per process, and the entry of the mob its launch
/// names (`mob_entry::MobEntry`) with what is bound to that mob.
#[doc(hidden)]
pub struct UnifiedRuntimeCore {
    #[cfg(feature = "extension-state")]
    extension_authority: Option<Arc<crate::extension_state::NativeAuthorityRegistry>>,
    // Immutable after construction — &self access
    /// The default mob's entry: the mob the launch names, which answers for
    /// a caller that names no mob. It is built with this state and lives as
    /// long as it.
    default_mob: mob_entry::MobEntry,
    /// The entries of the mobs the launch's mob set built for the host
    /// beside the default mob and manages now (`mob_entries`). Which mobs
    /// those are is the set's to say; the table holds none before a host
    /// builds such a mob.
    other_mobs: Arc<mob_entries::MobEntries>,
    /// The host's part of work orders: its exchange, opened at its first
    /// use, and the answers the order doors act through. The table of the
    /// other mobs shares the exchange's slot and tells it of a mob's load,
    /// and the mob runtime's process part carries a clone for the doors
    /// that are handed a mob runtime only.
    work_order_host: work_order_exchange_host::WorkOrderHost,
    /// Set when an explicit shutdown has run to its end; the drop path then
    /// has nothing to hand over.
    teardown_settled: AtomicBool,
    /// This runtime's claims on its state directories (see
    /// [`crate::state_dir_claim`]), held until a shutdown whose mob runtime
    /// stood down cleanly has run to its end, or until the runtime drops: the
    /// shutdown still drains console frames and stops modules after the mob
    /// runtime has released its own share.
    state_dir_claims: std::sync::Mutex<Vec<Arc<crate::state_dir_claim::StateDirClaim>>>,
    /// The report of the shutdown a [`RetainedTeardown`] ran, once it has
    /// run: the observable outcome of a dropped runtime's settlement.
    retained_teardown_report: Arc<std::sync::OnceLock<types::UnifiedRuntimeShutdownReport>>,
    post_spawn_hook: Option<PostSpawnHook>,
    post_reconcile_hook: Option<PostReconcileHook>,
    error_hook: SharedErrorHook,
    drain_timeout: Duration,

    // Fine-grained interior mutability
    module_runtime: Arc<tokio::sync::Mutex<MetaRuntimeHandle>>,
    shutting_down: AtomicBool,
    /// The runtime's close begins under this gate, serialized against a
    /// running publication of its bootstrap completion.
    close_gate: Arc<bootstrap_completion::RuntimeCloseGate>,
    mob_event_ingress: tokio::sync::Mutex<Option<MobEventIngress>>,
    /// A hint to drain early on first text, a full queue or a request leaving a backlog.
    first_text_ready: Arc<Notify>,
    /// Where the host hands the forwarder its own events about a member.
    host_member_events: HostMemberEvents,
    /// Optional observer for bootstrap phase transitions (set once).
    bootstrap_phase_observer: std::sync::OnceLock<UnifiedRuntimeBootstrapPhaseObserver>,
    event_log: Option<event_log::EventLogHandle>,
    console_log_store: Arc<dyn ConsoleLogStore>,
    /// How long the console log keeps the frames retention removes, when
    /// the host declared it ([`UnifiedRuntime::set_console_log_retention`]).
    /// None: the log keeps every frame.
    console_log_retention: Option<crate::console_aggregator::ConsoleLogRetention>,
    console_projection: std::sync::OnceLock<crate::console_aggregator::MetaConsoleAggregator>,
    /// What the builder asked the live doors to be (console voice and/or
    /// the external `meta/live/*` channel) plus the typed inputs retained
    /// from a persistent session service. `None` when the builder registered
    /// no live door; the runtime then behaves exactly as before.
    live_plan: Option<live_compose::LivePlan>,
    /// The one live composition per runtime, bound by
    /// [`UnifiedRuntime::compose_live`] after the runtime is shared.
    live_composition: tokio::sync::OnceCell<live_compose::LiveComposition>,
    console_events: ConsoleEventStore,
    implicit_delegate_retirement_task: tokio::sync::Mutex<Option<JoinHandle<()>>>,
    agent_memory_observer_task:
        tokio::sync::Mutex<Option<crate::memory::taint::TaintObserverGuard>>,
    agent_memory_steward_task: tokio::sync::Mutex<Option<JoinHandle<()>>>,

    // Cross-mob communication
    contact_directory: Option<crate::contact_directory::ContactDirectory>,
    /// The contact directory as the control listener reads it: a host sets
    /// its directory after the listener exists, so the listener reads this
    /// slot when a delivery arrives.
    control_contacts: crate::runtime::cross_mob_control::ContactDirectorySlot,
    peer_mob_handles: tokio::sync::RwLock<BTreeMap<String, cross_mob::PeerMobAuthority>>,
    /// Serve task of the cross-mob control listener, when one was started
    /// via [`UnifiedRuntime::start_control_listener`]. Aborted on shutdown
    /// like the other runtime-owned background tasks.
    cross_mob_control_task: tokio::sync::Mutex<Option<JoinHandle<()>>>,
    /// The dialable address the control listener actually bound
    /// (`tcp://ip:port` with the real port for `host:0` binds, or
    /// `uds:///path`). This is the address remote peers are told to put in
    /// their contact directories, and the address stamped into outbound
    /// remote wire requests as this gateway's control endpoint.
    cross_mob_control_advertised: std::sync::RwLock<Option<String>>,
    /// Long-lived Ed25519 signing identity for cross-process peering.
    /// `None` is the default for inproc-only deployments and tests;
    /// production gateways set this via
    /// [`UnifiedRuntime::set_gateway_peer_keys`] during bootstrap so the
    /// `meta/peer_pubkey` RPC can advertise it and the cross-mob control
    /// listener can sign its responses. A shared late-bound slot (the same
    /// pattern as the identity authority): the control listener may start
    /// before the host installs keys, and its serve task re-reads this
    /// slot per request.
    gateway_peer_keys: crate::runtime::cross_mob_control::ControlSignerSlot,
    /// Late-bound read-only host projection paired with `gateway_peer_keys`.
    /// The listener re-reads both slots, so listener-first and keys-first
    /// bootstrap orders converge on the same authenticated host identity.
    remote_host_facts: crate::runtime::cross_mob_control::HostFactsProviderSlot,
    /// Controller-owned durable endpoint-identity pins plus transient
    /// authenticated reachability. Installed from the same durable state root
    /// as `gateway_peer_keys`; absent for explicitly ephemeral gateways.
    remote_host_lifecycle:
        std::sync::RwLock<Option<Arc<crate::runtime::remote_host::RemoteHostLifecycle>>>,
    /// A corrupt/unreadable pairing file is retained as a typed refusal. The
    /// runtime may continue serving local work, but remote placement cannot
    /// silently start from an empty pin set.
    remote_host_lifecycle_error:
        std::sync::RwLock<Option<crate::runtime::remote_host::HostPairingError>>,
    /// Sole reconnect task. Probes are observations only and are aborted and
    /// joined before the control listener and mob authority shut down.
    remote_host_reconnect_task: tokio::sync::Mutex<Option<JoinHandle<()>>>,
    /// What the gateway's start found of the trust it is missing, set once
    /// by the gateway when it became ready and read by `meta/status` and by
    /// the `/healthz` summary, which counts its entries. A report only:
    /// nothing reads it to refuse, repair or send anything. Shared, because
    /// the health route is built before the start reports.
    start_missing_trust: Arc<std::sync::OnceLock<cross_mob::StartMissingTrust>>,

    // Optional ABAC enforcement shared by the console/SSE surfaces.
    access_controller: Option<crate::access::AccessController>,

    // The origins of other gateways' Console pages that the console routers
    // this runtime builds answer cross-origin, and the other gateways this
    // runtime's own Console page reads (`crate::console_listed_gateways`).
    // Both are empty unless the launch declares them.
    console_allowed_origins: crate::console_listed_gateways::ConsoleAllowedOrigins,
    console_listed_gateways: crate::console_listed_gateways::ConsoleListedGateways,

    // The runtime's durable decisions: the decision owner of its persistent
    // state directory, the decision ingresses its launch declares, and its
    // record of attested decide events. A runtime without a persistent
    // state directory keeps none.
    durable_decisions: crate::durable_decisions::RuntimeDecisions,

    // The Console's session fence record, shared by every console and SSE
    // route; it exists whether or not access control is installed.
    console_session_fences: crate::auth::session_fence::ConsoleSessionFences,

    // The host's opt-in to Flow Editor host deploys for callers that no
    // enforced access controller governs. Off by default.
    flow_editor_host_deploy: bool,

    // Whether the Console routers this runtime builds mount the Console's
    // MCP door (`POST /console/mcp`). Off by default.
    console_mcp_door: crate::http_console::ConsoleMcpDoor,

    // Whether the agent factories hold a provider credential store the host
    // chose instead of the process default, which a host deploy's `rkat`
    // process could not carry. Off by default.
    explicit_provider_credentials: bool,

    // Optional panel-capable store handle backing the console Memory
    // panel's read-only RPCs (§9.3). Any provider advertising
    // `MemoryPanelStore` serves it (M4 de-weld). Interior-mutable so
    // gateways can wire it after the runtime is shared (`Arc`), wherever
    // the store is constructed.
    memory_panel_store:
        std::sync::RwLock<Option<Arc<dyn crate::memory::capabilities::MemoryPanelStore>>>,
    /// Rebuildable detached-job health/status projection supplied by the
    /// host that owns the canonical Meerkat job service.
    job_health_projection: Arc<std::sync::RwLock<Option<serde_json::Value>>>,
    /// The stdio gateway's realm MCP administration (`meta/realm_mcp/*`):
    /// set once by the stdio gateway that composed it, so a runtime without
    /// it neither serves nor advertises the methods.
    realm_mcp_administration:
        std::sync::OnceLock<crate::rpc::realm_mcp_methods::RealmMcpAdministration>,
    /// Mob announcements: attached once by the host after boot, absent
    /// until then and in every host that did not enable them.
    mob_announcements: crate::mob_announcements::AnnouncementSlot,
    /// The serving side of the keyed inject plane on the cross-mob control
    /// channel. The control listener starts before the receiver is composed,
    /// so it re-reads this per request.
    keyed_inject_slot: crate::runtime::keyed_inject::KeyedInjectSlot,
    /// The trusted host's governance of Console sends, shared with every
    /// Console router this runtime builds.
    console_governed_ingress: crate::console_governed_ingress::ConsoleGovernedIngressSlot,
    /// The Console send path console schedule fires take, installed by the
    /// console router build (`crate::console_schedules`).
    console_schedule_doors: crate::console_schedules::ConsoleScheduleDoorSlot,
    /// The driver of the executor of the question sets this runtime's
    /// members ask (`crate::ask_user`): armed once the runtime keeps
    /// durable decisions and serves its long-term agents, stopped at
    /// shutdown.
    ask_user_driver: std::sync::Mutex<Option<crate::ask_user::AskUserDriver>>,

    // Meta-side label sidecar for mob- and run-scoped metadata
    metadata_table: Arc<RuntimeMetadataTable>,

    // Persistent metadata adapter (currently used for the structural-events
    // subscription cursor). Falls back to `InMemoryMetadataStore` when not
    // explicitly configured — see `UnifiedRuntimeBuilder::persistent_metadata`.
    persistent_metadata: Arc<dyn PersistentMetadataStore>,

    /// The console audit log, kept in `persistent_metadata` and shared by
    /// every console router this runtime builds; `None` when that store
    /// keeps no realm documents.
    console_audit: Option<Arc<crate::console_audit::ConsoleAuditLog>>,
    /// The console's person-addressed attention items
    /// ([`crate::console_replies`]), kept in `persistent_metadata` and shared
    /// by every console router this runtime builds; `None` when that store
    /// keeps no realm documents.
    console_attention: Option<Arc<crate::console_replies::ConsoleAttention>>,
    /// The host's record of the host facts of the responsibility register
    /// ([`crate::work_register_declaration`]), kept in `persistent_metadata`:
    /// one for all the mobs the host serves. What it holds for a mob is
    /// declared on that mob at every load of it.
    work_register: Arc<crate::work_register_declaration::WorkRegisterDeclarations>,
    /// The gating owner's state kept in `persistent_metadata`, once the
    /// composition keeps it (`keep_gating_state_in_realm`).
    gating_persistence: tokio::sync::Mutex<Option<GatingPersistence>>,
    /// The writer of that state, from when the composition keeps it; empty
    /// in a runtime that keeps its gating state in memory only, and in a
    /// launch that does not speak for its composition. The gating owner
    /// hands the ends of its gates over to be told once this writer has
    /// stored them ([`crate::gating_persistence::EndsToldOnceStored`]).
    gating_state_writer: crate::gating_persistence::GatingStateWriter,
}

/// What the composition does with the gating owner's state, once it was asked
/// to keep it (`keep_gating_state_in_realm`).
enum GatingPersistence {
    /// Kept in the realm's metadata store: the state's writer, and the task
    /// that writes it after every gating change.
    Kept {
        persistence: Arc<crate::gating_persistence::GatingStatePersistence>,
        task: Option<JoinHandle<()>>,
    },
    /// Read from the realm's metadata store and never written: the launch
    /// does not speak for its composition.
    ReadOnly,
}

enum MobEventIngress {
    Forwarder(MobEventForwarder),
}

struct MobEventForwarder {
    event_rx: Receiver<ForwardedMemberEvent>,
    task: JoinHandle<()>,
}

/// A forwarded member event: the wire-facing unified envelope plus a
/// drain-side alert extracted at ingest, while the member `AgentEvent` was
/// still typed. The alert never reaches the wire — the drain fires it on
/// the error hook (which gateways install after construction, so the
/// forwarder task cannot capture it) and forwards only the envelope.
struct ForwardedMemberEvent {
    envelope: EventEnvelope<UnifiedEvent>,
    alert: Option<ErrorEvent>,
    /// Which request of the event methods is answered this event. The
    /// envelope itself names no mob: its bytes are what a client reads.
    selection: EventSelection,
    /// The incarnation of the mob whose member's stream the event came
    /// from, as the stream was attached: an event of a mob that a later
    /// mob of the same id replaced keeps the earlier mob's. None for an
    /// event that came from no member stream of a mob the forwarder holds
    /// (a test's ingress), and unread for an event of the launch selection.
    mob_incarnation: Option<meerkat_core::service::MobIncarnationId>,
}

/// An event the host itself writes for one member of a mob it serves, for
/// every reader of that member's events: it takes the forwarder's way, so
/// it is selected, logged and projected as the member's own events are.
pub(crate) struct HostMemberEvent {
    /// The mob the member is of.
    pub(crate) mob_id: MobId,
    /// That mob's incarnation as the host held it when it wrote the event.
    pub(crate) mob_incarnation: meerkat_core::service::MobIncarnationId,
    /// The member the event is about.
    pub(crate) runtime_id: AgentRuntimeId,
    pub(crate) event_type: &'static str,
    pub(crate) payload: serde_json::Value,
}

/// Where the host hands its own member events to the forwarder.
#[derive(Clone)]
pub(crate) struct HostMemberEvents(Sender<HostMemberEvent>);

impl HostMemberEvents {
    /// How many host events wait for the forwarder at most.
    const QUEUE: usize = 64;

    /// Hand `event` to the forwarder. It never waits: on a host that drains
    /// no events the queue fills, and an event that finds it full is
    /// dropped and said so in the host's log. The event is a notice; the
    /// fact it tells is delivered on its own way.
    pub(crate) fn publish(&self, event: HostMemberEvent) {
        if let Err(error) = self.0.try_send(event) {
            let event = match &error {
                tokio::sync::mpsc::error::TrySendError::Full(event)
                | tokio::sync::mpsc::error::TrySendError::Closed(event) => event,
            };
            tracing::warn!(
                event_type = event.event_type,
                closed = matches!(error, tokio::sync::mpsc::error::TrySendError::Closed(_)),
                "a host member event was not forwarded: the forwarder's queue is full or closed"
            );
        }
    }
}

/// The forwarded form of a host member event, filed with `selection`, the
/// selection of its mob's events.
fn forwarded_host_member_event(
    event: HostMemberEvent,
    selection: EventSelection,
) -> ForwardedMemberEvent {
    let timestamp_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default();
    ForwardedMemberEvent {
        envelope: EventEnvelope {
            event_id: format!("evt-host-{}", uuid::Uuid::new_v4().simple()),
            // The envelope's source names the event's kind, not its author:
            // an agent event's is `agent`, and the transport refuses any
            // other word for it.
            source: "agent".to_string(),
            timestamp_ms,
            event: UnifiedEvent::Agent {
                agent_id: crate::member_comms_id::runtime_event_alias(&event.runtime_id),
                event_type: event.event_type.to_string(),
                payload: Some(event.payload),
            },
        },
        alert: None,
        selection,
        mob_incarnation: Some(event.mob_incarnation),
    }
}

/// Provider-free input to the real runtime drain for composition tests.
#[cfg(test)]
pub(crate) struct TestConsoleEventIngress(Sender<ForwardedMemberEvent>);

#[cfg(test)]
impl TestConsoleEventIngress {
    pub(crate) async fn send(
        &self,
        envelope: EventEnvelope<UnifiedEvent>,
    ) -> Result<(), &'static str> {
        self.0
            .send(ForwardedMemberEvent {
                envelope,
                alert: None,
                selection: EventSelection::Launch,
                mob_incarnation: None,
            })
            .await
            .map_err(|_| "test console ingress is closed")
    }
}

struct WorkGraphFactTailTask(Option<JoinHandle<()>>);

impl WorkGraphFactTailTask {
    fn take(&mut self) -> Option<JoinHandle<()>> {
        self.0.take()
    }
}

/// The hub of the WorkGraph facts of a mob whose WorkGraph service is
/// `service`, and the one task that feeds it from that service's realm: one
/// hub and one tail for the mob's entry, the launch mob's and any other
/// mob's of the host alike. A mob without a service has neither. The tail
/// idles until the hub has a subscriber, and ends when its holder takes or
/// drops it.
fn workgraph_fact_hub_and_tail(
    service: Option<&meerkat::WorkGraphService>,
) -> (
    Option<crate::workgraph_events::WorkGraphFactHub>,
    WorkGraphFactTailTask,
) {
    // The tail is a task: an entry made outside a runtime has no hub, as it
    // has none of its other tasks.
    let Some(service) = service.filter(|_| tokio::runtime::Handle::try_current().is_ok()) else {
        return (None, WorkGraphFactTailTask(None));
    };
    let hub = crate::workgraph_events::WorkGraphFactHub::new();
    let task = crate::workgraph_events::spawn_workgraph_fact_tail(
        service.clone(),
        hub.clone(),
        crate::workgraph_events::WorkGraphFactTailOptions::default(),
    );
    (Some(hub), WorkGraphFactTailTask(Some(task)))
}

/// Whose topology controller the default mob of a launch ends up with. The
/// table of the other mobs' entries is told that controller once, when it
/// is final, and builds every other mob's controller from it.
#[derive(Clone, Copy)]
enum LaunchTopology {
    /// The one the bootstrap builds from its topology configuration.
    OfTheBootstrap,
    /// The one the builder builds and installs after the bootstrap.
    OfTheBuilder,
}

impl UnifiedRuntimeCore {
    /// The default mob's entry: the mob the launch names, which answers for
    /// a caller that names no mob.
    fn default_mob(&self) -> &mob_entry::MobEntry {
        &self.default_mob
    }

    /// The default mob's entry, for the composition steps that run while the
    /// runtime is still exclusively owned.
    fn default_mob_mut(&mut self) -> &mut mob_entry::MobEntry {
        &mut self.default_mob
    }

    /// The table of the entries of the mobs this host serves beside its
    /// default mob.
    fn other_mobs(&self) -> &Arc<mob_entries::MobEntries> {
        &self.other_mobs
    }
}

impl UnifiedRuntime {
    fn assemble(core: UnifiedRuntimeCore, public_owner: MobRuntime) -> Self {
        // The table of the other mobs' entries removes what the console log
        // keeps under a mob's id before a mob is created under it, and it
        // asks the log the runtime holds. Every construction of a runtime
        // passes here, so the table is told the log this state holds
        // whichever way the state was put together: the library builder
        // puts its own log into the state after the bootstrap made one.
        core.other_mobs()
            .console_log_store_set(Arc::clone(&core.console_log_store));
        Self {
            core: Arc::new(core),
            public_owner: Some(public_owner),
            hand_over_on_drop: true,
        }
    }

    /// Take the runtime state out of this value to rebuild a runtime from it;
    /// this value then hands nothing over when it drops.
    #[allow(
        clippy::expect_used,
        reason = "the state Arc is shared only with a retained teardown, which exists only after drop"
    )]
    pub(crate) fn into_parts(mut self) -> (UnifiedRuntimeCore, MobRuntime) {
        self.hand_over_on_drop = false;
        let public_owner = self
            .public_owner
            .take()
            .expect("a live UnifiedRuntime has its public owner");
        let core = Arc::clone(&self.core);
        drop(self);
        let core = core
            .into_unique()
            .expect("a live UnifiedRuntime owns its runtime state alone");
        (core, public_owner)
    }

    pub(crate) fn from_parts_unchecked(core: UnifiedRuntimeCore, public_owner: MobRuntime) -> Self {
        Self::assemble(core, public_owner)
    }
}

/// A held bootstrap's prepared-mob activation, run first in its tracked
/// operation (see [`UnifiedRuntime::bootstrap_installed_identity_first_context_held_until`])
/// in the ruled order of the unheld path: lift the mob, then roster. The
/// lift runs to its end once it is entered, and its failure is the setup's
/// settlement. It does not start once the setup's terminal decision is
/// `Abort` (its deadline passed, or its caller went away): the activation
/// obligation is then dropped unconsumed, as a failed registration leaves
/// it, and the setup settles with that refusal.
///
/// Nothing is published before the lift: Core asks the mob's member build
/// preparer before each member it builds, and a member built before the
/// identity runtime is composed is held until the roster pass publishes its
/// tools ([`crate::identity_first::IdentityBuildPreparer`]).
fn held_setup_prelude(
    pending: crate::mob_handle_runtime::PendingMobActivation,
    observer: Option<UnifiedRuntimeBootstrapPhaseObserver>,
    terminal: Arc<crate::identity_first::held_bootstrap::HeldTerminal>,
) -> crate::identity_first::held_bootstrap::HeldSetupPrelude {
    Box::pin(async move {
        let report = |phase: UnifiedRuntimeBootstrapPhase| {
            if let Some(observer) = observer.as_ref() {
                observer(phase);
            }
        };
        terminal.check_pending()?;
        report(UnifiedRuntimeBootstrapPhase::RegisterPersistedOwners);
        report(UnifiedRuntimeBootstrapPhase::Activate);
        pending.activate().await.map_err(|error| {
            crate::identity_first::IdentityRuntimeError::Internal(format!(
                "activating the prepared mob: {error}"
            ))
        })?;
        report(UnifiedRuntimeBootstrapPhase::RestoreRoster);
        Ok(())
    })
}

impl std::ops::Deref for UnifiedRuntime {
    type Target = UnifiedRuntimeCore;

    fn deref(&self) -> &UnifiedRuntimeCore {
        self.core.state()
    }
}

impl std::ops::DerefMut for UnifiedRuntime {
    #[allow(
        clippy::expect_used,
        reason = "the state Arc is shared only with a retained teardown, which exists only after drop"
    )]
    fn deref_mut(&mut self) -> &mut UnifiedRuntimeCore {
        Arc::get_mut(&mut self.core)
            .expect("a live UnifiedRuntime owns its runtime state alone")
            .state_mut()
    }
}

/// The retained teardown of a runtime whose last public owner was dropped
/// without [`UnifiedRuntime::shutdown`].
///
/// Ownership of the whole runtime state transfers here at drop; the drop
/// path is disarmed only by this transfer (or by an explicit shutdown that
/// ran to its end), never by shutdown entry. The teardown waits for the
/// native lifecycle owner to close the mob's admission (it does so
/// atomically, only when the mob is idle, once its last public owner is
/// gone); a mob with entered work keeps everything, held here. After the
/// close it runs the existing awaited [`UnifiedRuntime::shutdown`] over the
/// same participants and reports its real outcome, including the terminal
/// mob teardown. Settlement is bounded by the executor that carries this
/// task: if that executor is gone, nothing has been settled and nothing is
/// claimed.
struct RetainedTeardown {
    core: Arc<dyn RuntimeState>,
}

impl RetainedTeardown {
    async fn run(self) {
        let mut closed = self
            .core
            .state()
            .default_mob()
            .mob_runtime
            .handle()
            .admission_closed();
        let reason = loop {
            if let Some(reason) = *closed.borrow_and_update() {
                break Some(reason);
            }
            if closed.changed().await.is_err() {
                // The actor is gone: its own teardown already ran.
                break None;
            }
        };
        let runtime = UnifiedRuntime {
            core: self.core,
            public_owner: None,
            hand_over_on_drop: false,
        };
        let report = runtime.shutdown().await;
        let observed = Arc::clone(&runtime.retained_teardown_report);
        drop(runtime);
        let report = observed.get_or_init(|| report);
        let terminal = &report.mob_terminal_shutdown;
        if report.cleanup_completed()
            && matches!(
                terminal,
                types::MobTerminalShutdownOutcome::Completed(native) if native.is_clean()
            )
        {
            tracing::info!(
                ?reason,
                "a dropped idle composition closed its admission and shut down"
            );
        } else {
            tracing::warn!(
                ?reason,
                cleanup_completed = report.cleanup_completed(),
                mob_terminal_shutdown = ?terminal,
                "a dropped idle composition shut down without complete cleanup"
            );
        }
    }
}

impl Drop for UnifiedRuntime {
    fn drop(&mut self) {
        let public_owner = self.public_owner.take();
        if !self.hand_over_on_drop
            || self
                .core
                .state()
                .teardown_settled
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let core = Arc::clone(&self.core);
        let Ok(executor) = tokio::runtime::Handle::try_current() else {
            // Nothing can settle without an executor; the state goes as it
            // would have before, and the mob keeps whatever it holds.
            return;
        };
        // This runtime's own public owner is released here; the native
        // lifecycle owner closes admission only once no public owner remains
        // and the mob is idle.
        drop(public_owner);
        executor.spawn(RetainedTeardown { core }.run());
    }
}

impl Drop for WorkGraphFactTailTask {
    fn drop(&mut self) {
        // A JoinHandle detaches on drop. Failed construction paths do not get
        // an async shutdown boundary, so abort here; graceful shutdown takes
        // the handle first and also joins it.
        if let Some(task) = self.0.take() {
            task.abort();
        }
    }
}

impl UnifiedRuntime {
    pub fn builder() -> UnifiedRuntimeBuilder {
        UnifiedRuntimeBuilder::default()
    }

    #[allow(
        unknown_lints,
        clippy::unused_async_trait_impl,
        reason = "preserve the async construction seam used by runtime bootstrap"
    )]
    pub(crate) async fn from_parts(
        mob_runtime: MobRuntime,
        module_runtime: MetaRuntimeHandle,
        persistent_metadata: Arc<dyn PersistentMetadataStore>,
        other_mobs: Arc<mob_entries::MobEntries>,
    ) -> Self {
        // The given runtime is the mob's public owner and stays with the
        // returned value; everything built below holds the observer side.
        let public_owner = mob_runtime.clone();
        // The gateway's link records are kept in its metadata store: the
        // process's one slot is filled here, for this mob and every mob the
        // process hosts beside it.
        public_owner
            .cross_gateway_links()
            .attach(Arc::clone(&persistent_metadata));
        let mob_runtime = mob_runtime.observer();
        // Construct the metadata table first so the structural-events store
        // can be wired with it — every projected envelope picks up the
        // matching mob/run labels at projection time.
        let metadata_table = Arc::new(RuntimeMetadataTable::new());
        let mob_events_store = MobEventsStore::new().with_metadata_table(metadata_table.clone());
        // The mob's one identity plane: the entry holds the wrapper's.
        let identity_plane = mob_runtime.identity_plane().clone();
        let identity_binding_wake = tokio::sync::watch::channel(0_u64).0;
        let identity_completion_ledger = Arc::new(HealthCompletionLedger::default());
        // The forwarder of member events is the process's; the monitor of
        // the identity streams watches this mob's plane and is its entry's.
        let (mob_event_ingress, identity_stream_health_task, host_member_events, first_text_ready) =
            Self::create_event_ingress(
                mob_runtime.handle(),
                mob_runtime.agent_mob_mcp_state(),
                mob_events_store.clone(),
                identity_plane.clone(),
                Arc::clone(&identity_completion_ledger),
                identity_binding_wake.subscribe(),
                Arc::downgrade(&other_mobs),
            );
        let mob_event_ingress = Some(mob_event_ingress);
        // Made before the reader of the mob's journal: the reader writes
        // the records of its members' kickoffs into them.
        let console_events = ConsoleEventStore::new();
        // The stores know their launch mob: asked for it by its id they
        // answer the launch mob's own store, never a second one.
        console_events.bind_launch_mob(mob_runtime.handle().mob_id());
        let mob_events_task = Self::spawn_mob_events_subscriber(
            mob_runtime.handle(),
            mob_events_store.clone(),
            persistent_metadata.clone(),
            mob_runtime.implicit_delegate_retirement_overrides(),
            mob_runtime.private_owners().clone(),
            mob_runtime.speaks_for_composition(),
            mob_runtime.work_order_host_slot(),
            console_events.clone(),
        );
        // The probe starts at construction while the error hook is installed
        // later (`set_error_hook`), so it holds the late-bound slot and reads
        // the hook at fire time.
        let error_hook: SharedErrorHook = Arc::new(std::sync::RwLock::new(None));
        let actor_loop_health = crate::actor_loop_health::ActorLoopHealth::shared();
        let actor_loop_probe_task = Self::spawn_actor_loop_probe(
            mob_runtime.handle(),
            Arc::clone(&error_hook),
            Arc::clone(&actor_loop_health),
        );
        if let Some(binary) = mob_runtime.binary_blob_store() {
            // The session store's own adapter: content-addressed image ids
            // match the ones persisted history carries. Where the host
            // keeps a mob's blobs apart it is the host's face of its
            // stores, which answers each mob's own: an event's images go
            // where that mob's sessions keep them.
            console_events.install_blob_store(match mob_runtime.host_blob_stores() {
                Some(stores) => stores.core(),
                None => Arc::new(crate::blob_store::Base64BlobStoreAdapter::new(binary)),
            });
        }
        // Agent-tool spawns (mob_spawn_member/delegate) project their members
        // into this runtime's console event store so spawned workers are
        // visible in the console without embedder-side workarounds.
        mob_runtime.install_console_spawn_sink(crate::console_spawn::ConsoleSpawnSink::for_mob(
            console_events.clone(),
            mob_runtime.handle().mob_id().as_str(),
        ));
        let workgraph_service = mob_runtime.workgraph_service();
        let (workgraph_fact_hub, workgraph_fact_tail_task) =
            workgraph_fact_hub_and_tail(workgraph_service.as_ref());
        let definition_edge_discovery =
            edge_reconcile::DefinitionWiringEdgeDiscovery::from_definition(
                mob_runtime.handle().definition(),
            )
            .map(|policy| Arc::new(policy) as Arc<dyn EdgeDiscovery>);
        let state_dir_claims = mob_runtime.state_dir_claim_refs();
        // A candidate launch appends its own audit rows and prunes no page:
        // the pages are the authoritative launch's.
        let prunes_the_console_audit = mob_runtime.speaks_for_composition();
        let console_audit = crate::console_audit::ConsoleAuditLog::over(
            Arc::clone(&persistent_metadata),
            crate::console_audit::ConsoleAuditLimits::default(),
        )
        .map(|log| {
            if prunes_the_console_audit {
                log
            } else {
                log.pruning_nothing()
            }
        })
        .map(Arc::new);
        let console_attention =
            crate::console_replies::ConsoleAttention::over(Arc::clone(&persistent_metadata))
                .map(Arc::new);
        // The table of the other mobs' entries builds each entry from the
        // launch's shared services, which exist from here on. It is given
        // the host's module runtime too: what that keeps under a mob's id is
        // released when a mob is created under the id.
        let console_log_store: Arc<dyn ConsoleLogStore> = Arc::new(InMemoryConsoleLogStore::new());
        // A launch that does not speak for its composition gives and
        // records no gating answer: its gating owner is frozen before
        // anything can reach it. It shows the gating state it is restored
        // from, where the composition keeps one, and changes none of it.
        let mut module_runtime = module_runtime;
        if !mob_runtime.speaks_for_composition() {
            module_runtime.freeze_gating();
        }
        let module_runtime = Arc::new(tokio::sync::Mutex::new(module_runtime));
        // The host's record of the register's host facts: a candidate
        // launch declares nothing and writes nothing. The record keeps the
        // handle of the launch's mob and reads through it, in every call,
        // whether the launch speaks; and it reads from the table of the
        // host's other mobs what stands under a mob's id, without loading
        // a mob. It holds the table weakly: the table holds the record.
        let standings: Arc<dyn crate::work_register_declaration::HostedMobStandings> =
            Arc::clone(&other_mobs) as _;
        let work_register = Arc::new(
            crate::work_register_declaration::WorkRegisterDeclarations::over(
                Arc::clone(&persistent_metadata),
                mob_runtime.handle(),
                Arc::downgrade(&standings),
            ),
        );
        drop(standings);
        let work_order_exchange = work_order_exchange_host::WorkOrderExchangeSlot::default();
        let work_order_host = work_order_exchange_host::WorkOrderHost::of_launch(
            work_order_exchange.clone(),
            Arc::clone(&persistent_metadata),
            &mob_runtime.handle(),
            mob_runtime.workgraph_service(),
            &other_mobs,
        );
        mob_runtime.bind_work_order_host(work_order_host.clone());
        other_mobs.bind_host(mob_entries::HostOfEntries {
            work_order_exchange,
            launch_mob: mob_runtime.clone(),
            persistent_metadata: Arc::clone(&persistent_metadata),
            metadata_table: Arc::clone(&metadata_table),
            error_hook: Arc::clone(&error_hook),
            console_events: console_events.clone(),
            console_projection: mob_console_log::ConsoleProjectionSlot::default(),
            console_log: mob_console_log::HostConsoleLog::new(Arc::clone(&console_log_store)),
            module_runtime: Arc::downgrade(&module_runtime),
            gating_state_writer: std::sync::OnceLock::new(),
            work_register: Arc::clone(&work_register),
        });
        // This is the launch mob's load: it is brought to the image of the
        // host's record before the runtime answers a request. Every other
        // mob of the host is brought to it when its entry is made. It is
        // also the first read of the record in this run: the release of
        // the rows of a mob incarnation that has ended since is asked here,
        // before this load is brought to the image of that read.
        work_register.bring_load(&mob_runtime.handle()).await;
        // The gating owner hands the ends of its gates over to be told once
        // the state that records them is written, from when this runtime
        // keeps that state (`keep_gating_state_in_realm` fills the writer).
        let gating_state_writer: crate::gating_persistence::GatingStateWriter =
            Arc::new(std::sync::OnceLock::new());
        module_runtime
            .lock()
            .await
            .tell_gating_ends_once_stored(Arc::new(
                crate::gating_persistence::EndsToldOnceStored::new(
                    Arc::downgrade(&module_runtime),
                    Arc::clone(&gating_state_writer),
                ),
            ));
        Self::assemble(
            UnifiedRuntimeCore {
                other_mobs,
                work_order_host,
                default_mob: mob_entry::MobEntry {
                    mob_runtime,
                    bootstrap_completion: std::sync::Mutex::new(
                        bootstrap_completion::CompletionSlot::Pending,
                    ),
                    bootstrap_edges_report: tokio::sync::RwLock::new(None),
                    pending_mob_activation: tokio::sync::Mutex::new(None),
                    bootstrap_member_build_wiring: None,
                    // Default the edge policy to the definition's declared wiring
                    // (auto_wire_orchestrator / role_wiring): upstream applies those
                    // rules only at spawn time and only from the non-orchestrator
                    // side, so bring-up order and restarts leave declared crews
                    // unwired (a downstream app, 2026-07-09). With the default installed,
                    // `reconcile_edges` converges the roster onto the declaration;
                    // embedder-supplied policies (builder) override it.
                    edge_discovery: definition_edge_discovery,
                    managed_dynamic_edges: Arc::new(tokio::sync::RwLock::new(BTreeSet::new())),
                    cross_mob_routes: std::sync::OnceLock::new(),
                    recorded_wake_contacts_supplied: std::sync::atomic::AtomicBool::new(false),
                    mob_events_subscriber_task: tokio::sync::Mutex::new(mob_events_task),
                    actor_loop_probe_task: tokio::sync::Mutex::new(actor_loop_probe_task),
                    actor_loop_health,
                    topology_controller: crate::topology_control::TopologyController::default(),
                    workgraph_service,
                    workgraph_fact_hub,
                    workgraph_fact_tail_task: tokio::sync::Mutex::new(workgraph_fact_tail_task),
                    identity_plane,
                    identity_binding_wake,
                    identity_completion_ledger,
                    session_bridge: None,
                    identity_first_context: Arc::default(),
                    console_identity_roster: Arc::new(std::sync::RwLock::new(None)),
                    discovery: None,
                    mob_events: mob_events_store,
                    continuity_mirror: tokio::sync::Mutex::new(None),
                    identity_stream_health_task: tokio::sync::Mutex::new(Some(
                        identity_stream_health_task,
                    )),
                    identity_request_services: std::sync::RwLock::new(None),
                    served_memory: std::sync::Mutex::new(None),
                    identity_composition: tokio::sync::Mutex::new(()),
                    #[cfg(test)]
                    memory_refusals: std::sync::Mutex::new(Vec::new()),
                    memory_refusal_logged: std::sync::Mutex::new(None),
                    #[cfg(test)]
                    memory_refusal_lines: std::sync::Mutex::new(Vec::new()),
                    console_log: mob_console_log::EntryConsoleEvents::default(),
                },
                #[cfg(feature = "extension-state")]
                extension_authority: None,
                teardown_settled: AtomicBool::new(false),
                state_dir_claims: std::sync::Mutex::new(state_dir_claims),
                retained_teardown_report: Arc::new(std::sync::OnceLock::new()),
                post_spawn_hook: None,
                post_reconcile_hook: None,
                error_hook,
                drain_timeout: DEFAULT_DRAIN_TIMEOUT,
                module_runtime,
                shutting_down: AtomicBool::new(false),
                close_gate: bootstrap_completion::RuntimeCloseGate::new(),
                mob_event_ingress: tokio::sync::Mutex::new(mob_event_ingress),
                first_text_ready,
                host_member_events,
                bootstrap_phase_observer: std::sync::OnceLock::new(),
                event_log: None,
                console_log_store,
                console_log_retention: None,
                console_projection: std::sync::OnceLock::new(),
                live_plan: None,
                live_composition: tokio::sync::OnceCell::new(),
                console_events,
                implicit_delegate_retirement_task: tokio::sync::Mutex::new(None),
                agent_memory_observer_task: tokio::sync::Mutex::new(None),
                agent_memory_steward_task: tokio::sync::Mutex::new(None),
                contact_directory: None,
                control_contacts: Default::default(),
                peer_mob_handles: tokio::sync::RwLock::new(BTreeMap::new()),
                cross_mob_control_task: tokio::sync::Mutex::new(None),
                cross_mob_control_advertised: std::sync::RwLock::new(None),
                gateway_peer_keys: crate::runtime::cross_mob_control::unsigned_control_signer(),
                remote_host_facts: crate::runtime::cross_mob_control::empty_host_facts_provider(),
                remote_host_lifecycle: std::sync::RwLock::new(None),
                remote_host_lifecycle_error: std::sync::RwLock::new(None),
                remote_host_reconnect_task: tokio::sync::Mutex::new(None),
                start_missing_trust: Arc::new(std::sync::OnceLock::new()),
                access_controller: None,
                console_allowed_origins: Default::default(),
                console_listed_gateways: Default::default(),
                durable_decisions: crate::durable_decisions::RuntimeDecisions::unavailable(),
                console_session_fences: crate::auth::session_fence::ConsoleSessionFences::detached(
                ),
                flow_editor_host_deploy: false,
                console_mcp_door: crate::http_console::ConsoleMcpDoor::Off,
                explicit_provider_credentials: false,
                memory_panel_store: std::sync::RwLock::new(None),
                job_health_projection: Arc::new(std::sync::RwLock::new(None)),
                realm_mcp_administration: std::sync::OnceLock::new(),
                mob_announcements: Default::default(),
                keyed_inject_slot: crate::runtime::keyed_inject::pending_keyed_inject_slot(),
                console_governed_ingress: Default::default(),
                console_schedule_doors: Default::default(),
                ask_user_driver: std::sync::Mutex::new(None),
                metadata_table,
                persistent_metadata,
                console_audit,
                console_attention,
                work_register,
                gating_persistence: tokio::sync::Mutex::new(None),
                gating_state_writer,
            },
            public_owner,
        )
    }

    /// Spawn a background task that opens a streaming subscription to
    /// the meerkat mob event ledger and projects each [`MobEvent`] into
    /// the runtime's [`MobEventsStore`]. The task resumes from the
    /// last-projected cursor recorded in `persistent_metadata`, so the
    /// SDK-side cursor is durable across meta restarts on
    /// SQLite-backed deployments.
    ///
    /// Returns `None` when there is no current tokio runtime (e.g. unit
    /// tests outside an async context); in that case the store is still
    /// usable via direct projection.
    ///
    /// `work_orders` is the slot the launch binds its part of work orders
    /// in. The task reads it at each event that ends a member's seat, not
    /// when it is made: the launch mob's task is made before the bind.
    ///
    /// `console_events` is the Console events of the mob: the task writes
    /// the records of its members' kickoffs into them.
    #[allow(clippy::too_many_arguments)]
    fn spawn_mob_events_subscriber(
        handle: MobHandle,
        store: MobEventsStore,
        persistent_metadata: Arc<dyn PersistentMetadataStore>,
        idle_retire_overrides: Option<
            crate::mob_handle_runtime::ImplicitDelegateRetirementOverrides,
        >,
        private_owners: crate::private_owners::PrivateOwners,
        speaks_for_composition: bool,
        work_orders: work_order_exchange_host::WorkOrderHostSlot,
        console_events: ConsoleEventStore,
    ) -> Option<JoinHandle<()>> {
        let runtime_handle = tokio::runtime::Handle::try_current().ok()?;
        Some(runtime_handle.spawn(run_mob_events_subscription_of_a_host(
            handle,
            store,
            persistent_metadata,
            idle_retire_overrides,
            private_owners,
            speaks_for_composition,
            work_orders,
            Some(member_kickoff_frame::KickoffRecords::of(console_events)),
        )))
    }

    /// Spawn the actor-loop liveness probe (see [`run_actor_loop_probe`]).
    ///
    /// The probe round trip is `MobHandle::status()` → `MobCommand::QueryPhase`:
    /// the cheapest command the handle exposes — the actor's handler is a pure
    /// in-memory phase read (`reply_tx.send(Ok(self.state()))`), read-only and
    /// O(1) — while still riding the same serialized command loop whose stall
    /// it exists to detect.
    ///
    /// Returns `None` when there is no current tokio runtime (e.g. unit
    /// tests outside an async context), like the events subscriber above.
    fn spawn_actor_loop_probe(
        handle: MobHandle,
        error_hook: SharedErrorHook,
        health: Arc<crate::actor_loop_health::ActorLoopHealth>,
    ) -> Option<JoinHandle<()>> {
        let runtime_handle = tokio::runtime::Handle::try_current().ok()?;
        Some(runtime_handle.spawn(run_actor_loop_probe(
            move || {
                let handle = handle.clone();
                async move { handle.status().await }
            },
            error_hook,
            health,
            actor_loop_probe_interval(),
            actor_loop_probe_budget(),
        )))
    }

    /// The actor-loop probe's shared verdict. Read by the identity-first
    /// delivery path (fail fast while a stall is open) and by
    /// `meta/member_health`.
    pub fn actor_loop_health(&self) -> &Arc<crate::actor_loop_health::ActorLoopHealth> {
        &self.default_mob().actor_loop_health
    }

    pub async fn bootstrap(
        mob_spec: MobBootstrapSpec,
        module_config: MetaConfig,
        timeout: Duration,
    ) -> Result<Self, UnifiedRuntimeBootstrapError> {
        crate::boxed_future::boxed(|| {
            Self::bootstrap_with_options(
                mob_spec,
                module_config,
                Vec::new(),
                timeout,
                RuntimeOptions::default(),
                Arc::new(InMemoryMetadataStore::new()),
            )
        })
        .await
    }

    pub async fn bootstrap_with_options(
        mob_spec: MobBootstrapSpec,
        module_config: MetaConfig,
        module_agent_events: Vec<EventEnvelope<UnifiedEvent>>,
        timeout: Duration,
        options: RuntimeOptions,
        persistent_metadata: Arc<dyn PersistentMetadataStore>,
    ) -> Result<Self, UnifiedRuntimeBootstrapError> {
        crate::boxed_future::boxed(|| {
            Self::bootstrap_with_options_and_topology(
                mob_spec,
                module_config,
                module_agent_events,
                timeout,
                options,
                persistent_metadata,
                crate::topology_control::TopologyBootstrapConfig::default(),
            )
        })
        .await
    }

    /// Bootstrap the legacy runtime with the ordinary defaults plus an
    /// explicit optional topology-control configuration.
    ///
    /// This is the concise opt-in for embedders that do not otherwise need
    /// custom module events, runtime options, or metadata storage.
    pub async fn bootstrap_with_topology(
        mob_spec: MobBootstrapSpec,
        module_config: MetaConfig,
        timeout: Duration,
        topology: crate::topology_control::TopologyBootstrapConfig,
    ) -> Result<Self, UnifiedRuntimeBootstrapError> {
        crate::boxed_future::boxed(|| {
            Self::bootstrap_with_options_and_topology(
                mob_spec,
                module_config,
                Vec::new(),
                timeout,
                RuntimeOptions::default(),
                Arc::new(InMemoryMetadataStore::new()),
                topology,
            )
        })
        .await
    }

    /// Legacy bootstrap with an explicit optional topology-control seam.
    ///
    /// The default remains query-only with mutation disabled. Supplying an
    /// editable policy does not bypass console authentication or ABAC; every
    /// RPC mutation is still authorized against both endpoint resources.
    /// Supplying `state_path` makes desired additions, suppression tombstones,
    /// revisions, idempotency records, and recovery journals durable.
    #[allow(clippy::too_many_arguments)]
    pub async fn bootstrap_with_options_and_topology(
        mob_spec: MobBootstrapSpec,
        module_config: MetaConfig,
        module_agent_events: Vec<EventEnvelope<UnifiedEvent>>,
        timeout: Duration,
        options: RuntimeOptions,
        persistent_metadata: Arc<dyn PersistentMetadataStore>,
        topology: crate::topology_control::TopologyBootstrapConfig,
    ) -> Result<Self, UnifiedRuntimeBootstrapError> {
        crate::boxed_future::boxed(|| {
            Self::bootstrap_with_launch_topology(
                mob_spec,
                module_config,
                module_agent_events,
                timeout,
                options,
                persistent_metadata,
                topology,
                LaunchTopology::OfTheBootstrap,
            )
        })
        .await
    }

    /// [`Self::bootstrap_with_options`] for the builder. The builder builds
    /// the topology controller of its launch itself, after this returns,
    /// and tells the table of the other mobs' entries then
    /// (`MobEntries::bind_launch_topology`); until it does, the table
    /// builds no entry.
    async fn bootstrap_for_the_builder(
        mob_spec: MobBootstrapSpec,
        module_config: MetaConfig,
        module_agent_events: Vec<EventEnvelope<UnifiedEvent>>,
        timeout: Duration,
        options: RuntimeOptions,
        persistent_metadata: Arc<dyn PersistentMetadataStore>,
    ) -> Result<Self, UnifiedRuntimeBootstrapError> {
        crate::boxed_future::boxed(|| {
            Self::bootstrap_with_launch_topology(
                mob_spec,
                module_config,
                module_agent_events,
                timeout,
                options,
                persistent_metadata,
                crate::topology_control::TopologyBootstrapConfig::default(),
                LaunchTopology::OfTheBuilder,
            )
        })
        .await
    }

    /// The bootstrap behind [`Self::bootstrap_with_options_and_topology`]
    /// and the builder's: `launch_topology` says whose topology controller
    /// the launch's default mob ends up with, the one built here from
    /// `topology` or one the builder installs afterwards.
    #[allow(clippy::too_many_arguments)]
    async fn bootstrap_with_launch_topology(
        mob_spec: MobBootstrapSpec,
        module_config: MetaConfig,
        module_agent_events: Vec<EventEnvelope<UnifiedEvent>>,
        timeout: Duration,
        options: RuntimeOptions,
        persistent_metadata: Arc<dyn PersistentMetadataStore>,
        topology: crate::topology_control::TopologyBootstrapConfig,
        launch_topology: LaunchTopology,
    ) -> Result<Self, UnifiedRuntimeBootstrapError> {
        let mut mob_spec = mob_spec;
        let topology_authority = mob_spec.definition.id.to_string();
        let topology_controller = match topology.state_path {
            Some(path) => {
                crate::topology_control::TopologyController::load_or_default(topology.policy, path)
            }
            None => crate::topology_control::TopologyController::new(topology.policy),
        }
        .map_err(|error| UnifiedRuntimeBootstrapError::Topology(error.to_string()))?;
        topology_controller
            .bind_authority(topology_authority)
            .await
            .map_err(|error| UnifiedRuntimeBootstrapError::Topology(error.to_string()))?;
        // Every composition wires its mob's member builds the same way
        // (`gateway_wiring::MemberBuildWiring`). A spec that brings no build
        // preparer gets the bootstrap's wiring. With a declared agent
        // customizer it is armed now, before the mob restores anything, so a
        // member the start builds is held until the roster pass publishes its
        // tools. Without one it is deferred: undecided until the host
        // completes the bootstrap. An identity bootstrap that finds a
        // customizer decides for it, and from then on the wiring publishes
        // each identity member's tools right before Core builds the member,
        // as the builder's and the gateways' wiring do; an identity
        // bootstrap that finds none, and the activation without an identity
        // context, decide that there is none. While it is undecided, every
        // build of an agent created at run time is refused for now, so no
        // such agent is built from its row before the host's build step, if
        // it has one, was asked: a wake leaves it dormant, and a fresh seat
        // (one the start owes it, or its create's kickoff spawn) stays
        // owed until the call that decides has Core seat it. The
        // declaration comes
        // off the spec here: `MobRuntime::prepare` refuses a spec that still
        // carries one, which nothing would wire.
        let declared_customizer = mob_spec.agent_customizer.take();
        let bootstrap_member_build_wiring = if mob_spec.member_build_preparer.is_some() {
            None
        } else {
            Some(match declared_customizer {
                Some(customizer) => crate::gateway_wiring::MemberBuildWiring::declared(customizer),
                None => crate::gateway_wiring::MemberBuildWiring::deferred(),
            })
        };
        let mob_spec = match bootstrap_member_build_wiring.as_ref() {
            Some(wiring) => wiring.install(mob_spec),
            None => mob_spec,
        };
        // The launch's composition asks this runtime's table of entries for
        // the member wiring of every mob its mob set builds for the host
        // beside the default mob. It is installed before the mob set exists:
        // the set's first verb can already build such a mob.
        let other_mobs = mob_entries::MobEntries::new();
        let mob_spec =
            mob_spec
                .with_host_mob_entry_wiring(Arc::clone(&other_mobs)
                    as Arc<dyn crate::mob_handle_runtime::HostMobEntryWiring>);
        // `prepare`, not `bootstrap`: an identity-first resume of a persistent
        // log must stay Stopped until its continuity owners are registered,
        // because the lift is what triggers session revival.
        //
        // Stated where the mob is prepared: this unified runtime binds its
        // part of work orders to the mob runtime it builds here, so until
        // it has, the answers the mob's members ask are not known.
        let (mob_runtime, pending_mob_activation) = crate::boxed_future::boxed(|| {
            MobRuntime::prepare(
                mob_spec,
                work_order_exchange_host::WorkOrderHostPart::WillBeBound,
            )
        })
        .await
        .map_err(UnifiedRuntimeBootstrapError::Mob)?;
        let runtime_options = options.clone();
        let module_start_result = std::thread::spawn(move || {
            start_meta_runtime_with_options(module_config, module_agent_events, timeout, options)
        })
        .join();

        match module_start_result {
            Ok(Ok(module_runtime)) => {
                let mut runtime = crate::boxed_future::boxed(|| {
                    Self::from_parts(mob_runtime, module_runtime, persistent_metadata, other_mobs)
                })
                .await;
                let mob = runtime.default_mob_mut();
                mob.topology_controller = topology_controller;
                mob.bootstrap_member_build_wiring = bootstrap_member_build_wiring;
                if matches!(launch_topology, LaunchTopology::OfTheBootstrap) {
                    // The controller of the launch is final: every other mob
                    // of the host gets its own from it.
                    runtime
                        .other_mobs()
                        .bind_launch_topology(&runtime.default_mob().topology_controller)
                        .await;
                }
                // Configuration-only; dispatches nothing into the mob.
                runtime
                    .configure_implicit_delegate_retirement(&runtime_options)
                    .await;
                let staged = pending_mob_activation.is_some();
                *runtime.default_mob().pending_mob_activation.lock().await = pending_mob_activation;
                if staged {
                    // DEFERRED, not skipped. Reconciliation here would take the
                    // non-identity authority path (no identity context exists
                    // yet) and wire or unwire through a Stopped mob. It runs
                    // after activation, through the identity context, and
                    // `bootstrap_edges_report` stays None until then so an
                    // observer cannot read an absent report as "reconciled, no
                    // changes".
                    tracing::info!(
                        "identity-first resume: mob left Stopped pending continuity registration; \
                         bootstrap edge reconciliation deferred until activation"
                    );
                } else {
                    crate::boxed_future::boxed(|| {
                        runtime.reconcile_bootstrap_edges_if_configured()
                    })
                    .await;
                    // The mob runs: its links to members of other mobs of
                    // this process are read from its rows, once.
                    crate::boxed_future::boxed(|| runtime.restore_cross_mob_wake_routes()).await;
                    // And the wake contacts the gateway recorded for its
                    // members' links to other gateways are handed to it.
                    crate::boxed_future::boxed(|| runtime.supply_recorded_wake_contacts()).await;
                }
                Ok(runtime)
            }
            Ok(Err(error)) => {
                let startup_error = UnifiedRuntimeBootstrapError::Module(error);
                crate::boxed_future::boxed(|| {
                    Self::rollback_mob_runtime(mob_runtime, startup_error)
                })
                .await
            }
            Err(_) => {
                let startup_error = UnifiedRuntimeBootstrapError::ModuleStartupThreadPanicked;
                crate::boxed_future::boxed(|| {
                    Self::rollback_mob_runtime(mob_runtime, startup_error)
                })
                .await
            }
        }
    }

    /// Complete bootstrap when the host declares that no identity context
    /// will be installed. Agent tools can retain an identity slot even for
    /// this composition, so slot presence alone cannot discharge activation.
    ///
    /// Identity compositions must instead use
    /// [`Self::install_and_bootstrap_identity_first_context`] to register
    /// continuity owners before resumed sessions become runnable.
    ///
    /// On `Ok` it mints the runtime's bootstrap completion
    /// ([`Self::take_bootstrap_completion`]), also when nothing was pending:
    /// a runtime built by a legacy constructor ([`Self::bootstrap`] and the
    /// `bootstrap_with_*` family) is already active, but it has no
    /// completion until this returns.
    ///
    /// A runtime whose spec declares an agent customizer
    /// (`MobBootstrapSpec::with_agent_customizer`) is refused
    /// (`InvalidConfig`): it holds every identity member it builds until an
    /// identity bootstrap publishes the member's tools, so without one they
    /// would stay held for good.
    ///
    /// On a runtime from [`Self::bootstrap`] or the `bootstrap_with_*`
    /// family whose spec declares no agent customizer, the first `Ok` call
    /// also settles that the composition has none: an agent created at run
    /// time whose fresh seat was refused until the bootstrap completed (one
    /// the mob's start owed its seat, or one created with a first message
    /// since) is seated from its record now, once. A later call asks for
    /// nothing again.
    pub async fn activate_without_identity_context(&mut self) -> Result<(), MobRuntimeError> {
        if self.default_mob().identity_first_context.get().is_some() {
            return Err(MobRuntimeError::InvalidConfig(
                "cannot activate without identity authority after an identity context is installed"
                    .to_string(),
            ));
        }
        if self
            .default_mob()
            .bootstrap_member_build_wiring
            .as_ref()
            .is_some_and(crate::gateway_wiring::MemberBuildWiring::is_declared)
        {
            return Err(MobRuntimeError::InvalidConfig(
                "cannot activate without an identity context: the spec declares an agent \
                 customizer (MobBootstrapSpec::with_agent_customizer), so the identity members \
                 the mob builds are held until an identity bootstrap publishes their tools; \
                 bootstrap an identity context (install_and_bootstrap_identity_first_context)"
                    .to_string(),
            ));
        }
        // The host declares that no identity context will be installed, so
        // a wiring that waited to learn of an agent customizer composes
        // none. Decided before the lift: a seat the lift's own start owes
        // an agent created at run time is built from its record, as it is
        // on a composition that never had a customizer.
        let decided_without_customizer = self
            .default_mob()
            .bootstrap_member_build_wiring
            .as_ref()
            .is_some_and(crate::gateway_wiring::MemberBuildWiring::decide_without_customizer);
        let pending = self
            .default_mob()
            .pending_mob_activation
            .lock()
            .await
            .take();
        if let Some(pending) = pending {
            self.report_bootstrap_phase(UnifiedRuntimeBootstrapPhase::Activate);
            if let Err(error) = pending.activate().await {
                self.report_bootstrap_phase(UnifiedRuntimeBootstrapPhase::FailureCleanup);
                self.shutdown().await;
                return Err(error);
            }
            self.reconcile_bootstrap_edges_if_configured().await;
        }
        if decided_without_customizer {
            // The fresh seats the wiring refused while it was undecided are
            // owed: the call that made the decision asks Core once to seat
            // them (a mob that was already running when the runtime was
            // bootstrapped ran its start's pass before the decision). It
            // never fails the activation: an agent Core could not seat
            // stays owed its seat, and Core's next start, or the next
            // change of the mob's identities, seats it.
            //
            // A candidate launch whose mob reads stopped does not ask: a
            // stopped mob seats nothing, so its answer would say nothing of
            // the seats owed, and the pass a start runs also carries out the
            // endings the mob holds owed, which a candidate must not start.
            // The seats owed stay owed, unweighed, for the authoritative
            // launch, which lifts the mob.
            if self.candidate_over_stopped_mob().await {
                tracing::info!(
                    "candidate launch: the stored mob reads stopped, so Core is not asked to \
                     seat the agents owed their seat; the authoritative launch lifts the mob, \
                     and its start seats them"
                );
            } else {
                let still_owed = self
                    .default_mob()
                    .mob_runtime
                    .handle()
                    .seat_owed_store_owned_identities()
                    .await;
                if !still_owed.is_empty() {
                    tracing::warn!(
                        identities = ?still_owed,
                        "agents created at run time stay owed their seat after the activation \
                         without an identity context asked Core to seat them"
                    );
                }
            }
        }
        self.restore_cross_mob_wake_routes().await;
        self.supply_recorded_wake_contacts().await;
        self.mint_bootstrap_completion();
        Ok(())
    }

    /// Whether this launch is a candidate whose mob reads stopped: the one
    /// predicate the identity runtime asks too
    /// (`identity_first::runtime::candidate_launch_over_stopped_mob`).
    async fn candidate_over_stopped_mob(&self) -> bool {
        crate::identity_first::runtime::candidate_launch_over_stopped_mob(
            !self.speaks_for_composition(),
            &self.default_mob().mob_runtime.handle(),
        )
        .await
    }

    /// Install the observer for [`UnifiedRuntimeBootstrapPhase`] transitions.
    /// Returns `false` (and keeps the first) when one is already installed.
    pub fn set_bootstrap_phase_observer(
        &self,
        observer: UnifiedRuntimeBootstrapPhaseObserver,
    ) -> bool {
        self.bootstrap_phase_observer.set(observer).is_ok()
    }

    fn report_bootstrap_phase(&self, phase: UnifiedRuntimeBootstrapPhase) {
        if let Some(observer) = self.bootstrap_phase_observer.get() {
            observer(phase);
        }
    }

    /// Run bootstrap edge reconciliation if this runtime was configured for it.
    ///
    /// One rule, shared by the immediate path and the deferred identity-first
    /// path, so the two cannot drift on WHEN reconciliation is owed.
    async fn reconcile_bootstrap_edges_if_configured(&self) {
        if self.default_mob().edge_discovery.is_some()
            || self.default_mob().topology_controller.revision().await > 0
            || self.default_mob().topology_controller.has_pending().await
        {
            let report = self.reconcile_edges().await;
            *self.default_mob().bootstrap_edges_report.write().await = Some(report);
        }
    }

    /// Bootstrap edge reconciliation report, if edge discovery was configured.
    ///
    /// Inspect after `build()` to detect incomplete startup topology.
    /// Returns `None` if no edge discovery was configured.
    pub async fn bootstrap_edges_report(&self) -> Option<UnifiedRuntimeReconcileEdgesReport> {
        self.default_mob().bootstrap_edges_report().await
    }

    /// Register an error hook after construction. Useful when the runtime
    /// is built via `bootstrap()` rather than the builder.
    pub fn set_error_hook(&mut self, hook: ErrorHook) {
        *self
            .error_hook
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(hook.clone());
        if let Some(identity_runtime) = self.identity_runtime_ref() {
            identity_runtime.set_error_hook(Some(hook));
        }
    }

    /// Start the event log ingestion engine. Must be called after
    /// construction (the builder calls this automatically when event_log
    /// config is provided).
    pub fn start_event_log(&mut self, config: EventLogConfig) {
        let handle = event_log::start_event_log(config, current_error_hook(&self.error_hook));
        self.event_log = Some(handle);
    }

    pub(crate) fn console_events(&self) -> ConsoleEventStore {
        self.console_events.clone()
    }

    /// A §9.3 memory-event sink projecting typed memory-plane events onto
    /// the console timeline (standard `ConsoleIdentityEventEnvelope`,
    /// `event_type = "memory.*"`). Must be called from async context — the
    /// sink captures the current runtime handle so sync emitters
    /// (store/taint/guard code) can fire-and-forget.
    pub fn memory_event_sink(&self) -> Arc<dyn crate::memory::events::MemoryEventSink> {
        console_memory_event_sink(self.console_events())
    }

    /// Register an observer for gating pending-entry resolutions
    /// (decisions and timeout fallbacks) — the seam the memory steward's
    /// gated promotions commit through (§10.2).
    ///
    /// Where this runtime keeps its gating state across restarts, the
    /// observer is told of the end of a gate once that state, which holds
    /// the record of the end, is written: from a task of the runtime, after
    /// the call that ended the gate. One task tells the ends to every
    /// observer of this runtime, in the order they were decided. While the
    /// write fails nobody is told; the write is tried again, and the ends
    /// are told once each, in their order, after the write that succeeds.
    /// So no observer acts on an end, an approval included, whose record a
    /// restart would not find, or before an end that was decided before
    /// it. A runtime that keeps its gating state in memory only tells
    /// the observer inside the call that ends the gate. So does a launch
    /// that does not speak for its composition (a candidate): the stored
    /// state is another launch's, no write of it is made for an observer
    /// there, and the launch says so in a warning of its census when one is
    /// registered.
    ///
    /// The first observer is also told of the timeouts the launch applied
    /// when it restored its gating state: that restore runs before any
    /// observer exists, and its notices are held for this one. They are
    /// told as every end is: once the state that records them is written
    /// where the runtime keeps it, and inside this call where it does not.
    pub async fn register_gating_resolution_observer(
        &self,
        observer: Arc<dyn crate::runtime::GatingResolutionObserver>,
    ) {
        if !self.speaks_for_composition() {
            tracing::warn!(
                "candidate launch census: an observer of the ends of gating requests is \
                 registered; no write of the gating state is made for it in this launch, \
                 before it is told or afterwards"
            );
        }
        let due = {
            let mut owner = self.module_runtime.lock().await;
            owner.register_gating_resolution_observer(observer);
            owner.gating_notices_due()
        };
        // Delivered after the owner's lock is released: an observer may
        // take other owners.
        due.deliver();
    }

    /// Test builds only: how many gating-resolution observers are
    /// registered with this runtime.
    #[cfg(test)]
    pub(crate) async fn gating_resolution_observers_in_tests(&self) -> usize {
        self.module_runtime
            .lock()
            .await
            .gating_resolution_observers_in_tests()
    }

    /// Internal accessor used by console-facing RPC routers to share the
    /// in-memory structural mob events store without holding a full
    /// runtime reference.
    pub(crate) fn mob_events_store(&self) -> MobEventsStore {
        self.default_mob().mob_events.clone()
    }

    pub fn binary_blob_store(&self) -> Option<Arc<dyn crate::blob_store::BinaryBlobStore>> {
        self.default_mob().mob_runtime.binary_blob_store()
    }

    /// Publish the latest rebuildable detached-job observability projection.
    ///
    /// Lifecycle remains owned by Meerkat's generated job machine; this slot
    /// exists only so status, capability, console, and health surfaces can
    /// expose the host-owned projection without a parallel semantic store.
    pub fn set_job_health_projection(&self, projection: Option<serde_json::Value>) {
        *self
            .job_health_projection
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = projection;
    }

    pub fn job_health_projection(&self) -> Option<serde_json::Value> {
        self.job_health_projection
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Serve the stdio gateway's realm MCP administration on this runtime's
    /// stdio dispatcher. Set once, by the stdio gateway that composed it;
    /// `false` when it was already set (the first stands).
    pub(crate) fn serve_realm_mcp(
        &self,
        administration: crate::rpc::realm_mcp_methods::RealmMcpAdministration,
    ) -> bool {
        self.realm_mcp_administration.set(administration).is_ok()
    }

    /// The realm MCP administration this runtime serves, when the stdio
    /// gateway composed one.
    pub(crate) fn realm_mcp_administration(
        &self,
    ) -> Option<&crate::rpc::realm_mcp_methods::RealmMcpAdministration> {
        self.realm_mcp_administration.get()
    }

    pub(crate) fn module_runtime_handle(&self) -> Arc<tokio::sync::Mutex<MetaRuntimeHandle>> {
        Arc::clone(&self.module_runtime)
    }

    pub(crate) fn mobpack_runtime_catalog_state_snapshot(
        &self,
    ) -> crate::mobpack::MobpackRuntimeCatalogState {
        let loaded_modules = self
            .module_runtime
            .try_lock()
            .map(|runtime| runtime.loaded_modules())
            .unwrap_or_default();
        let has_peer_mob_handles = self
            .peer_mob_handles
            .try_read()
            .map(|handles| !handles.is_empty())
            .unwrap_or(false);
        let mut runtime_methods = vec![
            "meta/capabilities".to_string(),
            "meta/models/catalog".to_string(),
            "meta/spawn_member".to_string(),
            "meta/list_members".to_string(),
            "meta/get_member".to_string(),
            "meta/run_flow".to_string(),
            "meta/list_flows".to_string(),
            "meta/list_runs".to_string(),
        ];
        runtime_methods.extend(
            crate::rpc::MOBPACK_AUTHORING_METHODS
                .iter()
                .map(std::string::ToString::to_string),
        );
        if self.has_contact_directory() {
            runtime_methods.push("meta/cross_mob/directory".to_string());
        }
        if (has_peer_mob_handles && self.has_inproc_contacts()) || self.has_remote_contacts() {
            runtime_methods.extend([
                "meta/cross_mob/wire".to_string(),
                "meta/cross_mob/unwire".to_string(),
                "meta/cross_mob/send".to_string(),
            ]);
        }
        let mob_handle = self.mob_handle();
        let definition = mob_handle.definition();
        // The runtime projects its own definition, as the host.
        let (runtime_flow_rows, runtime_agent_definition_sources, runtime_skill_realms) =
            crate::mobpack::with_host_path_skill_reads(|| {
                (
                    crate::mobpack::runtime_flow_registry_rows_from_definition(definition),
                    crate::mobpack::runtime_agent_definition_sources_from_definition(definition),
                    crate::mobpack::runtime_skill_realms_from_definition(definition),
                )
            });
        crate::mobpack::MobpackRuntimeCatalogState {
            loaded_modules,
            runtime_methods,
            has_contact_directory: self.has_contact_directory(),
            has_peer_mob_handles,
            has_inproc_contacts: self.has_inproc_contacts(),
            runtime_flow_rows,
            runtime_agent_definition_sources,
            runtime_skill_realms,
        }
    }

    /// The session bridge for identity-first operations, if configured, as
    /// an exported view carrying the mob's public owner (D67).
    pub fn session_bridge(&self) -> Option<crate::identity_first::PublicSessionBridge> {
        self.default_mob().public_session_bridge(self.mob_runtime())
    }

    /// The identity-first context as an exported view carrying the mob's
    /// public owner (D67).
    pub fn identity_first_context(
        &self,
    ) -> Option<crate::identity_first::PublicIdentityFirstContext> {
        self.default_mob()
            .public_identity_first_context(self.mob_runtime())
    }

    /// The identity runtime as an exported view carrying the mob's public
    /// owner (D67).
    pub fn identity_runtime(&self) -> Option<crate::identity_first::PublicIdentityRuntime> {
        self.default_mob()
            .public_identity_runtime(self.mob_runtime())
    }

    /// The composition's own (non-owning) identity runtime, for its internal
    /// holders: they are back-edges and never keep the mob owned.
    pub(crate) fn identity_runtime_ref(
        &self,
    ) -> Option<&Arc<crate::identity_first::IdentityRuntime>> {
        self.default_mob().identity_runtime_ref()
    }

    pub async fn remember_agent_memory(
        &self,
        realm: &str,
        identity: &crate::identity_first::AgentIdentity,
        memory: crate::identity_first::NewAgentMemory,
    ) -> Result<crate::identity_first::AgentMemoryRecord, crate::identity_first::AgentMemoryError>
    {
        let runtime = self.identity_runtime_ref().ok_or_else(|| {
            crate::identity_first::AgentMemoryError::InvalidConfig(
                "identity-first runtime is not configured".to_string(),
            )
        })?;
        runtime.remember_agent_memory(realm, identity, memory).await
    }

    pub async fn recall_agent_memory(
        &self,
        request: crate::identity_first::AgentMemoryRecallRequest,
    ) -> Result<
        Vec<crate::identity_first::AgentMemoryRecord>,
        crate::identity_first::AgentMemoryError,
    > {
        let runtime = self.identity_runtime_ref().ok_or_else(|| {
            crate::identity_first::AgentMemoryError::InvalidConfig(
                "identity-first runtime is not configured".to_string(),
            )
        })?;
        runtime.recall_agent_memory(request).await
    }

    pub async fn forget_agent_memory(
        &self,
        realm: &str,
        identity: &crate::identity_first::AgentIdentity,
        memory_id: &str,
    ) -> Result<
        crate::identity_first::AgentMemoryForgetResult,
        crate::identity_first::AgentMemoryError,
    > {
        let runtime = self.identity_runtime_ref().ok_or_else(|| {
            crate::identity_first::AgentMemoryError::InvalidConfig(
                "identity-first runtime is not configured".to_string(),
            )
        })?;
        runtime
            .forget_agent_memory(realm, identity, memory_id)
            .await
    }

    pub fn attach_identity_first_context(
        &mut self,
        context: Arc<crate::identity_first::IdentityFirstRuntimeContext>,
    ) {
        self.install_identity_first_context_authority(context);
    }

    /// Install identity authority before applying the initial roster.
    ///
    /// The gateway builds its base [`UnifiedRuntime`] before callback-backed
    /// identity providers are available. Identity bootstrap can partially
    /// materialize a roster before a later member fails, so the context must be
    /// visible to [`Self::shutdown`] before bootstrap starts. On failure this
    /// method drives the complete runtime shutdown order before returning the
    /// error.
    pub async fn install_and_bootstrap_identity_first_context(
        &mut self,
        context: Arc<crate::identity_first::IdentityFirstRuntimeContext>,
        roster: &[crate::identity_first::DurableAgentSpec],
    ) -> Result<crate::identity_first::RestoreFlowResult, crate::identity_first::IdentityRuntimeError>
    {
        self.install_identity_first_context(context);
        self.bootstrap_installed_identity_first_context(roster)
            .await
    }

    /// The first phase of [`Self::install_and_bootstrap_identity_first_context`]:
    /// install the identity authority so [`Self::identity_runtime`] answers
    /// and [`Self::shutdown`] finds the context, without consuming a pending
    /// mob activation, registering any persisted continuity owner, restoring
    /// the identity roster or starting an identity supervisor. (The mob and
    /// the runtime's base modules may already be running.) A host binds to
    /// the installed identity view between this and
    /// [`Self::bootstrap_installed_identity_first_context`]; if it refuses,
    /// the ordinary [`Self::shutdown`] cleans up the installed context.
    ///
    /// Installing withdraws a bootstrap completion not yet taken (see
    /// [`Self::take_bootstrap_completion`]): the runtime's bootstrap is then
    /// the identity bootstrap that follows, which mints again when it
    /// succeeds. [`Self::attach_identity_first_context`] leaves it as it is.
    pub fn install_identity_first_context(
        &mut self,
        context: Arc<crate::identity_first::IdentityFirstRuntimeContext>,
    ) {
        // The runtime's bootstrap is now its identity bootstrap: a classic
        // activation's completion not yet taken no longer attests it.
        self.withdraw_bootstrap_completion();
        self.install_identity_first_context_authority(context);
    }

    /// The second phase of [`Self::install_and_bootstrap_identity_first_context`]
    /// for the context [`Self::install_identity_first_context`] installed:
    /// register each roster identity's customizer-tool dispatcher and
    /// activate the pending mob, then restore the roster. On failure it
    /// drives the complete runtime shutdown order before returning.
    ///
    /// On a runtime from [`Self::bootstrap`] or the `bootstrap_with_*`
    /// family, this is where the member builds are wired as the builder
    /// wires them, when the spec declared an agent customizer
    /// (`MobBootstrapSpec::with_agent_customizer`), the identity runtime has
    /// one installed or the context carries one: the customizer becomes the
    /// runtime's own when none is installed, and from the lift on
    /// `customize_build` runs right before each build of an identity's
    /// member (the first wake after a restart included), whose build carries
    /// the tools it published. A build the lift itself makes is held and
    /// customized by the roster pass, after the build and before its run. A
    /// declared customizer also covers the members the mob built before this
    /// bootstrap: they are held the same way. The runtime and the context
    /// carry the declared customizer or none; another one is refused here:
    /// the context is installed by then, but the customizer, its tool
    /// registry and the build preparer are not, and the runtime shuts down.
    /// Without a customizer the member builds stay as Core makes them, and
    /// the bootstrap settles that the composition has none: an agent
    /// created at run time whose fresh seat was refused until the bootstrap
    /// completed is seated from its record, once. The held variants do the
    /// same.
    pub async fn bootstrap_installed_identity_first_context(
        &mut self,
        roster: &[crate::identity_first::DurableAgentSpec],
    ) -> Result<crate::identity_first::RestoreFlowResult, crate::identity_first::IdentityRuntimeError>
    {
        self.bootstrap_installed_identity_first_context_inner(roster)
            .await
    }

    /// [`Self::bootstrap_installed_identity_first_context_held_until`],
    /// waiting for an aborted pass's settlement and this runtime's failure
    /// shutdown ([`Self::finish_held_identity_bootstrap`]) before it returns:
    /// this call is not bounded by the setup deadline.
    pub async fn bootstrap_installed_identity_first_context_held(
        &mut self,
        roster: &[crate::identity_first::DurableAgentSpec],
        deadline: meerkat_mob::HeldSpawnDeadline,
        complete: HeldIdentityCompletion,
    ) -> Result<crate::identity_first::RestoreFlowResult, crate::identity_first::IdentityRuntimeError>
    {
        match self
            .bootstrap_installed_identity_first_context_held_until(roster, deadline, complete)
            .await?
        {
            crate::identity_first::HeldBootstrapStart::Activated(restored) => Ok(restored),
            crate::identity_first::HeldBootstrapStart::Unsettled(settlement) => {
                Err(self.finish_held_identity_bootstrap(settlement).await)
            }
        }
    }

    /// [`Self::bootstrap_installed_identity_first_context`] holding the
    /// roster's freshly created members before their publication, with the
    /// whole setup bounded by `deadline`: a prepared mob's activation
    /// (registering the persisted owners, publishing the customizer tools,
    /// converging the persisted authority, lifting the mob, in that order)
    /// and then the roster pass. Both run in the identity runtime's tracked
    /// operation, never in this caller's future, so a blocked step neither
    /// delays this call past `deadline` nor is cancelled by it.
    ///
    /// Once every roster identity is held, `complete` receives the held
    /// members, their finished surfaces and the pass's
    /// [`crate::identity_first::HeldCompletion`]: an `Ok` recorded before the
    /// deadline is the pass's choice `Activate`, and Core then accepts or
    /// expires each member's own activation against the same deadline (per
    /// member, not atomic). It returns
    /// [`crate::identity_first::HeldBootstrapStart::Activated`] once the
    /// roster pass completed, with each member's actual outcome: never a
    /// blanket success.
    ///
    /// Anything else returns
    /// [`crate::identity_first::HeldBootstrapStart::Unsettled`], at the
    /// setup's terminal `Abort` at the latest: the tracked operation still
    /// owns whatever setup it entered, or the settlement is already resolved
    /// with the refusal or failure. This runtime is not shut down yet: the
    /// caller first closes whatever admission it owns, then calls
    /// [`Self::finish_held_identity_bootstrap`]. `Err` is returned only when
    /// no identity-first context is installed.
    pub async fn bootstrap_installed_identity_first_context_held_until(
        &mut self,
        roster: &[crate::identity_first::DurableAgentSpec],
        deadline: meerkat_mob::HeldSpawnDeadline,
        complete: HeldIdentityCompletion,
    ) -> Result<
        crate::identity_first::HeldBootstrapStart,
        crate::identity_first::IdentityRuntimeError,
    > {
        use crate::identity_first::{HeldBootstrapSettlement, HeldBootstrapStart};
        // The setup's one terminal decision exists before anything of the
        // setup awaits, so the deadline bounds all of it.
        let terminal = Arc::new(crate::identity_first::held_bootstrap::HeldTerminal::new(
            deadline,
        ));
        let Some(context) = self.default_mob().identity_first_context.get().cloned() else {
            return Err(crate::identity_first::IdentityRuntimeError::Internal(
                "no identity-first context is installed to bootstrap".to_string(),
            ));
        };
        if let Err(error) = self.bind_bootstrap_member_build_wiring(&context).await {
            return Ok(HeldBootstrapStart::Unsettled(
                HeldBootstrapSettlement::resolved(error),
            ));
        }
        // The ruled activation order is unchanged (see the unheld path): a
        // held setup runs it first in its tracked operation. The bootstrap
        // edges are reconciled after the roster pass, as on the unheld path.
        let pending = self
            .default_mob()
            .pending_mob_activation
            .lock()
            .await
            .take();
        let reconcile_after_roster = pending.is_some();
        let prelude = match pending {
            Some(pending) => Some(held_setup_prelude(
                pending,
                self.bootstrap_phase_observer.get().cloned(),
                Arc::clone(&terminal),
            )),
            None => {
                self.report_bootstrap_phase(UnifiedRuntimeBootstrapPhase::RestoreRoster);
                None
            }
        };
        match context
            .bootstrap_roster_held_after(roster, terminal, prelude, complete)
            .await
        {
            Ok(HeldBootstrapStart::Activated(result)) => {
                if reconcile_after_roster {
                    self.reconcile_bootstrap_edges_if_configured().await;
                }
                // As on the unheld path: the bootstrap's lifecycle side
                // effects run before it answers.
                context.runtime.settle_lifecycle_projection().await;
                self.restore_cross_mob_wake_routes().await;
                self.supply_recorded_wake_contacts().await;
                self.mint_bootstrap_completion();
                Ok(HeldBootstrapStart::Activated(result))
            }
            // The setup did not activate: whatever it entered still settles
            // in its tracked operation, and this runtime's failure shutdown
            // waits for `finish_held_identity_bootstrap`, after the caller has
            // closed its own admission.
            Ok(unsettled @ HeldBootstrapStart::Unsettled(_)) => Ok(unsettled),
            // Refused before its admission, or refused or failed before its
            // terminal decision: nothing is left to settle, and the caller
            // still closes its admission before this runtime shuts down.
            Err(error) => Ok(HeldBootstrapStart::Unsettled(
                HeldBootstrapSettlement::resolved(error),
            )),
        }
    }

    /// Settle a held bootstrap that did not activate: await its settlement
    /// (not bounded: whatever setup it entered, the members' aborts until Core
    /// has settled each and the host callback's join), then drive this
    /// runtime's complete failure shutdown, and return the bootstrap's error.
    pub async fn finish_held_identity_bootstrap(
        &mut self,
        settlement: crate::identity_first::HeldBootstrapSettlement,
    ) -> crate::identity_first::IdentityRuntimeError {
        let error = match settlement.settled().await {
            Err(error) => error,
            Ok(_) => crate::identity_first::IdentityRuntimeError::Internal(
                "an aborted held identity bootstrap settled as a success".to_string(),
            ),
        };
        self.report_bootstrap_phase(UnifiedRuntimeBootstrapPhase::FailureCleanup);
        self.shutdown().await;
        error
    }

    async fn bootstrap_installed_identity_first_context_inner(
        &mut self,
        roster: &[crate::identity_first::DurableAgentSpec],
    ) -> Result<crate::identity_first::RestoreFlowResult, crate::identity_first::IdentityRuntimeError>
    {
        let Some(context) = self.default_mob().identity_first_context.get().cloned() else {
            return Err(crate::identity_first::IdentityRuntimeError::Internal(
                "no identity-first context is installed to bootstrap".to_string(),
            ));
        };
        if let Err(error) = self.bind_bootstrap_member_build_wiring(&context).await {
            self.report_bootstrap_phase(UnifiedRuntimeBootstrapPhase::FailureCleanup);
            self.shutdown().await;
            return Err(error);
        }
        // The ruled activation order: the lift precedes rostering, because a
        // Stopped mob seats nothing. Nothing is published before the lift:
        // Core asks the mob's member build preparer before each member it
        // builds, and a member built before the identity runtime is composed
        // is held until the roster pass publishes its tools.
        let pending = self
            .default_mob()
            .pending_mob_activation
            .lock()
            .await
            .take();
        // The bootstrap edges are reconciled once the roster pass has seated
        // the roster, in every bootstrap mode: every mode seats each roster
        // identity, the lazy modes included, and Core wires a Dormant member
        // without waking it. A report taken before the pass would name the
        // members it is about to seat as missing.
        let reconcile_after_roster = pending.is_some();
        if let Some(pending) = pending {
            self.report_bootstrap_phase(UnifiedRuntimeBootstrapPhase::RegisterPersistedOwners);
            self.report_bootstrap_phase(UnifiedRuntimeBootstrapPhase::Activate);
            if let Err(error) = pending.activate().await {
                self.report_bootstrap_phase(UnifiedRuntimeBootstrapPhase::FailureCleanup);
                self.shutdown().await;
                return Err(crate::identity_first::IdentityRuntimeError::Internal(
                    format!("activating the prepared mob: {error}"),
                ));
            }
        }
        self.report_bootstrap_phase(UnifiedRuntimeBootstrapPhase::RestoreRoster);
        match context.bootstrap_roster(roster).await {
            Ok(result) => {
                if reconcile_after_roster {
                    self.reconcile_bootstrap_edges_if_configured().await;
                }
                // The side effects of the bootstrap's own lifecycle steps,
                // and those a stopped process still owed, run before the
                // bootstrap answers.
                context.runtime.settle_lifecycle_projection().await;
                self.restore_cross_mob_wake_routes().await;
                self.supply_recorded_wake_contacts().await;
                self.mint_bootstrap_completion();
                Ok(result)
            }
            Err(error) => {
                self.report_bootstrap_phase(UnifiedRuntimeBootstrapPhase::FailureCleanup);
                self.shutdown().await;
                Err(error)
            }
        }
    }

    /// Bind the member build wiring [`Self::bootstrap`] installed, if it
    /// installed one, to `context`'s identity runtime. The identity bootstrap
    /// binds it before it lifts the mob, so with an agent customizer every
    /// build from the lift on is prepared, and the builds a declared wiring
    /// held before are published by the roster pass; without one a deferred
    /// wiring is decided for none, stays inert, and has Core seat the agents
    /// created at run time whose fresh seat it refused while undecided. A
    /// customizer or registry that conflicts with the
    /// spec's declaration is refused before the customizer, its registry or
    /// the preparer is installed.
    async fn bind_bootstrap_member_build_wiring(
        &self,
        context: &crate::identity_first::IdentityFirstRuntimeContext,
    ) -> Result<(), crate::identity_first::IdentityRuntimeError> {
        let Some(wiring) = self.default_mob().bootstrap_member_build_wiring.as_ref() else {
            return Ok(());
        };
        wiring
            .bind_at_identity_bootstrap(
                context,
                self.default_mob().mob_runtime.session_service().cloned(),
            )
            .await
            .map_err(crate::identity_first::IdentityRuntimeError::Internal)
    }

    fn install_identity_first_context_authority(
        &mut self,
        context: Arc<crate::identity_first::IdentityFirstRuntimeContext>,
    ) {
        // The identity runtime serves a candidate launch exactly when this
        // runtime does not speak for its composition: the mark follows the
        // runtime's own authority, whoever built the context, so a host
        // that builds its own cannot leave it out.
        if !self.speaks_for_composition() {
            context.runtime.mark_candidate_launch();
        }
        self.install_identity_first_flow_target_provisioner(&context.runtime);
        // The probe's verdict reaches the identity delivery path through the
        // identity runtime (and from there its session bridge): a send issued
        // while a stall is open fails fast instead of queueing behind it.
        context
            .runtime
            .install_actor_loop_health(Arc::clone(&self.default_mob().actor_loop_health));
        // The mob has one identity runtime slot, the plane its wrapper and
        // its entry both hold: this one write attaches the authority for
        // every holder.
        self.default_mob()
            .mob_runtime
            .install_identity_runtime_authority(Arc::clone(&context.runtime));
        // A respawned or delivery-repaired identity member keeps its
        // idle-retire opt-in: the continuity rebind carries it to the new
        // session.
        if let Some(overrides) = self
            .default_mob()
            .mob_runtime
            .implicit_delegate_retirement_overrides()
        {
            context.runtime.install_session_rotation_observer(Arc::new(
                crate::mob_handle_runtime::IdleRetireRotationObserver::new(
                    overrides,
                    self.default_mob().mob_runtime.handle().mob_id().to_string(),
                ),
            ));
        }
        // Let completion-cursor reads credit the completions a member's actor
        // already published but the health monitor has not credited yet,
        // replayed from meerkat's retained session events. Installed before
        // the binding observer, so the monitor's first binding-woken attach
        // already knows it may replay.
        if let Some(session_service) = self.default_mob().mob_runtime.session_service().cloned() {
            context
                .runtime
                .install_pending_completion_drain(Arc::new(ReplayedCompletionDrain {
                    session_service,
                    ledger: Arc::clone(&self.default_mob().identity_completion_ledger),
                }));
        }
        // After the authority is visible: the install itself wakes the
        // monitor once, for bindings that predate it.
        context
            .runtime
            .install_member_binding_observer(self.default_mob().identity_binding_wake.clone());
        // The family of changes and reads of the mob's long-term agents is
        // attached with the identity authority: its reads are served from
        // here on, and its changes once the launch attaches its identity
        // policy. It builds one value and starts nothing.
        self.attach_identity_reads(&context.runtime);
        self.default_mob().identity_first_context.install(context);
        // The members' questions are served from here on, whatever the
        // launch's identity policy (`crate::ask_user`).
        self.serve_ask_user();
        if let Some(projection) = self.console_projection.get() {
            projection.update_identity_authority("default", self.identity_runtime_ref().cloned());
        }
    }

    pub(crate) fn install_identity_first_flow_target_provisioner(
        &self,
        runtime: &Arc<crate::identity_first::IdentityRuntime>,
    ) {
        mob_identity_plane::install_flow_target_provisioner(
            &self.default_mob().mob_runtime.handle(),
            runtime,
        );
    }

    /// Ask the identity context's roster again and reconcile the desired
    /// topology; `None` when no identity context is installed. This is the
    /// default mob's form of the operation: it asks the identity context
    /// of the mob the launch names.
    pub async fn refresh_desired_topology(
        &self,
    ) -> Result<
        Option<crate::identity_first::RestoreFlowResult>,
        crate::identity_first::IdentityRuntimeError,
    > {
        self.default_mob_resolved().refresh_desired_topology().await
    }

    /// Make every identity-first identity a member of Core's mob before
    /// handing control to concrete mob APIs; Core materializes each member on
    /// its first delivery ([`crate::identity_first::IdentityRuntime::materialize_all_required`]).
    pub async fn materialize_identity_first_for_flow(
        &self,
    ) -> Result<Vec<meerkat_mob::MemberDeliveryScope>, crate::identity_first::IdentityRuntimeError>
    {
        match self.identity_runtime_ref() {
            Some(runtime) => runtime.materialize_all_required_tracked().await,
            None => Ok(Vec::new()),
        }
    }

    /// Return the mob/run label sidecar table.
    ///
    /// Meta owns this table — meerkat-mob has no concept of mob- or
    /// run-level labels. Apps use it to attach external context (repo,
    /// branch, customer, deployment, environment) to a mob or a flow run.
    pub fn metadata_table(&self) -> &Arc<RuntimeMetadataTable> {
        &self.metadata_table
    }

    /// Install the shared access controller. Console routers built after
    /// this call enforce (and live-serve) the ABAC configuration. A mob
    /// created under an id is known to the controller by nothing it held
    /// of an earlier mob of that id.
    pub fn set_access_controller(&mut self, controller: crate::access::AccessController) {
        controller.bind_default_mob(&crate::member_key::DefaultMob::new(
            self.default_mob().mob_id().clone(),
        ));
        self.other_mobs().keep_access_controller(&controller);
        self.access_controller = Some(controller);
    }

    /// Keep what a gateway launch lists for its console: the origins of
    /// other gateways' Console pages that may read this runtime's Console
    /// routes, and the other gateways its own Console page reads. A launch
    /// composes both before it builds a console router
    /// ([`crate::gateway_composition::GatewayRuntimeBootstrapPlan`]); a Rust
    /// host gives them to its builder. Neither changes while the runtime
    /// serves.
    pub(crate) fn keep_console_listings(
        &mut self,
        origins: crate::console_listed_gateways::ConsoleAllowedOrigins,
        gateways: crate::console_listed_gateways::ConsoleListedGateways,
    ) {
        self.console_allowed_origins = origins;
        self.console_listed_gateways = gateways;
    }

    /// The origins of other gateways' Console pages that the console
    /// routers this runtime builds answer cross-origin
    /// (`console_allowed_origins`). They answer the browser's cross-origin
    /// checks for exactly these origins, and refuse a request from one
    /// while access control is off; with no listed origin, the default,
    /// every route answers as it did before the list existed.
    pub fn console_allowed_origins(
        &self,
    ) -> &crate::console_listed_gateways::ConsoleAllowedOrigins {
        &self.console_allowed_origins
    }

    /// The other gateways this runtime's Console page reads, which the
    /// console routers it builds serve as the `gateways` key of the
    /// experience document; with no listed gateway, the default, the
    /// document has no such key. The list grants nothing: each listed
    /// gateway decides what it answers.
    pub fn console_listed_gateways(
        &self,
    ) -> &crate::console_listed_gateways::ConsoleListedGateways {
        &self.console_listed_gateways
    }

    /// Install the Console's session fence record, conventionally
    /// [`crate::ConsoleSessionFences::open_in_state_dir`] over the gateway's
    /// state directory. Console and SSE routers built after this call refuse
    /// every token issued before its principal's fence, and end the streams
    /// and voice sessions such tokens opened when a fence is set. Without
    /// one the runtime holds a record with no file, which refuses to set a
    /// fence. On a candidate launch the record writes nothing: the
    /// principals it accepts a token without `exp` for are kept in this
    /// process only. The composition's personal accounts on MCP servers read
    /// the same record: a revocation suspends the revoked person's accounts
    /// in the private members opened before it.
    pub fn set_console_session_fences(
        &mut self,
        fences: crate::auth::session_fence::ConsoleSessionFences,
    ) {
        if !self.speaks_for_composition() {
            fences.keep_non_expiring_notes_in_process();
        }
        if let Some(accounts) = self.mob_runtime().personal_mcp_accounts() {
            accounts.bind_session_fences(fences.clone());
        }
        self.console_session_fences = fences;
    }

    /// The Console's session fence record.
    pub fn console_session_fences(&self) -> &crate::auth::session_fence::ConsoleSessionFences {
        &self.console_session_fences
    }

    /// Whether the Flow Editor on the reference app router may run `rkat` on
    /// this host for callers that no enforced access controller governs:
    /// `meta/mobpacks/deploy` with `execute: true` and
    /// `meta/mobpacks/validate` with `rkat_validate: true`. Off by default,
    /// so without an access controller that grants `mobpack.deploy` both are
    /// refused (deploys stay plans, validation stays structural).
    ///
    /// Allowed, every caller the route admits may deploy: on an open console
    /// that is every process that can reach the listener, whichever user
    /// runs it. An enforced access controller keeps deciding per caller
    /// either way. Routers built after this call use it. The bundled
    /// gateways set it from `--allow-flow-editor-host-deploy`.
    pub fn allow_flow_editor_host_deploy(&mut self, allowed: bool) {
        self.flow_editor_host_deploy = allowed;
    }

    /// Mount, or not, the Console's MCP door on the Console routers this
    /// runtime builds: `POST /console/mcp`, the Console's own operations as
    /// MCP tools for the caller the Console's own routes take the request
    /// for. Off by default: a request for the path then finds no route.
    /// Routers built after this call use it. The bundled gateways set it
    /// from the launch's `console_mcp`, and a host that builds the runtime
    /// itself from [`UnifiedRuntimeBuilder::console_mcp`].
    pub fn serve_console_mcp(&mut self, enabled: bool) {
        self.console_mcp_door = crate::http_console::ConsoleMcpDoor::switched(enabled);
    }

    /// Whether the Console routers this runtime builds mount the Console's
    /// MCP door ([`Self::serve_console_mcp`]).
    pub fn serves_console_mcp(&self) -> bool {
        self.console_mcp_door == crate::http_console::ConsoleMcpDoor::On
    }

    /// Record whether this runtime's agent factories hold a provider
    /// credential store the host chose instead of the process default: the
    /// builder records its own `provider_auth_persistence`, and the bundled
    /// gateways record a launch's store, and the stdio gateway a launch
    /// whose members build from a native realm or with a member auth
    /// binding. A host deploy carries none of them: `meta/mobpacks/deploy`
    /// with `execute: true` runs `rkat mob run` in a process of its own,
    /// which would resolve provider credentials in the process default store
    /// and configuration. While this is set, the runtime's RPC and its Flow
    /// Editor refuse such a deploy with `-32004`
    /// (`data.kind = "provider_credentials_not_carried"`), whatever grant or
    /// opt-in the caller has; deploy plans still answer. Routers built after
    /// this call use it.
    pub fn set_explicit_provider_credentials(&mut self, explicit: bool) {
        self.explicit_provider_credentials = explicit;
    }

    /// Whether this runtime's agent factories hold a host-chosen provider
    /// credential store (see [`Self::set_explicit_provider_credentials`]).
    pub(crate) fn has_explicit_provider_credentials(&self) -> bool {
        self.explicit_provider_credentials
    }

    /// Wire the bundled sqlite memory store into the console Memory panel
    /// (§9.3). `&self` deliberately: gateways construct the store next to
    /// the memory subsystem wiring, which may run after the runtime is
    /// `Arc`-shared. Routers built *after* this call serve the panel RPCs.
    pub fn set_console_identity_roster(
        &self,
        roster: Arc<crate::identity_first::MutableRosterProvider>,
    ) {
        *self
            .default_mob()
            .console_identity_roster
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(roster);
    }

    pub fn console_identity_roster(
        &self,
    ) -> Option<Arc<crate::identity_first::MutableRosterProvider>> {
        self.default_mob().console_identity_roster()
    }

    /// Attach the mob announcement owner. Once per runtime: `false` when one
    /// is already attached.
    pub fn attach_mob_announcements(
        &self,
        service: crate::mob_announcements::AnnouncementService,
    ) -> bool {
        self.mob_announcements.set(service).is_ok()
    }

    /// The attached mob announcement owner, when the host enabled them.
    pub fn mob_announcements(&self) -> Option<crate::mob_announcements::AnnouncementService> {
        self.mob_announcements.get().cloned()
    }

    /// The slot the mob announcement owner attaches to, for a surface built
    /// before it attaches: the console reads it at each request.
    pub(crate) fn mob_announcements_slot(&self) -> crate::mob_announcements::AnnouncementSlot {
        std::sync::Arc::clone(&self.mob_announcements)
    }

    /// Seal what the keyed inject plane of the cross-mob control channel
    /// serves. Once per runtime, from pending: `false` when it is already
    /// sealed. Gateways seal it through
    /// [`crate::mob_announcements::compose_keyed_inject_plane`].
    pub fn seal_keyed_inject(
        &self,
        serving: crate::runtime::keyed_inject::KeyedInjectServing,
    ) -> bool {
        crate::runtime::keyed_inject::seal_keyed_inject_slot(&self.keyed_inject_slot, serving)
            .is_ok()
    }

    /// The contact directory and the signing-key slot that delivery to
    /// members on peer gateways uses.
    pub(crate) fn peer_delivery_access(
        &self,
    ) -> Option<(
        crate::contact_directory::ContactDirectory,
        crate::runtime::cross_mob_control::ControlSignerSlot,
    )> {
        self.contact_directory
            .clone()
            .map(|contacts| (contacts, Arc::clone(&self.gateway_peer_keys)))
    }

    pub fn set_memory_panel_store(
        &self,
        store: Arc<dyn crate::memory::capabilities::MemoryPanelStore>,
    ) {
        *self
            .memory_panel_store
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(store);
    }

    pub fn memory_panel_store(
        &self,
    ) -> Option<Arc<dyn crate::memory::capabilities::MemoryPanelStore>> {
        self.memory_panel_store
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// The realm-scoped WorkGraph service backing the `meta/workgraph/*`
    /// RPC group and the console experience section, seeded from the
    /// bootstrap spec. There is deliberately NO late setter (round-5 S3): the
    /// admission guards — the cross-process sidecar and the agent tool-plane
    /// slots — freeze at `MobRuntime::bootstrap`, so a service wired in
    /// after the fact would silently run guard-degraded. Wire workgraph
    /// through `MobBootstrapSpec::with_workgraph_service` (plus
    /// `with_workgraph_admission_slot`/`with_workgraph_admission_sidecar`)
    /// or the stock spec constructors, which do all three.
    pub fn workgraph_service(&self) -> Option<meerkat::WorkGraphService> {
        self.default_mob().workgraph_service.clone()
    }

    /// Report of the bootstrap-time migration of member-bound attention
    /// bindings into their mob realm (`None` without a WorkGraph service).
    pub fn workgraph_realm_migration(
        &self,
    ) -> Option<std::sync::Arc<crate::workgraph_realm::WorkGraphRealmMigrationReport>> {
        self.default_mob().mob_runtime.workgraph_realm_migration()
    }

    /// How this runtime's start left the attention ledger of its WorkGraph
    /// store: what the runtime obeys, as its start steps answered it, set
    /// once at the start and never changed after. It is not what a
    /// configuration document says: a document changed after the start is
    /// obeyed at the next start. `None` without a WorkGraph service.
    ///
    /// A runtime built with
    /// [`UnifiedRuntimeBuilder::workgraph_attention_host_keys`] answers what
    /// that statement came to over the store it runs on (`not_taken` over a
    /// store that keeps no attention ledger); one that was given no
    /// statement answers `not_opted_in`.
    pub fn workgraph_attention_ledger_start(
        &self,
    ) -> Option<crate::workgraph_wiring::WorkGraphAttentionLedgerStart> {
        self.default_mob()
            .mob_runtime
            .workgraph_attention_ledger_start()
    }

    /// Clone the runtime's lossy WorkGraph fact hub when WorkGraph is
    /// configured. Every subscriber must begin with a durable pull; the hub
    /// has no replay or state authority.
    pub fn workgraph_fact_hub(&self) -> Option<crate::workgraph_events::WorkGraphFactHub> {
        self.default_mob().workgraph_fact_hub.clone()
    }

    /// Composition-time storage durability resolution (H1/H2) carried from
    /// the bootstrap spec, reported by `meta/status` /
    /// `meta/capabilities`. `None` when the spec was composed externally
    /// without a declaration.
    pub fn resolved_storage(&self) -> Option<crate::storage_health::ResolvedStorageSummary> {
        self.default_mob().mob_runtime.resolved_storage()
    }

    /// Install the trusted host's governance of Console sends
    /// ([`crate::console_governed_ingress`]). A Console send to an identity
    /// it governs then reaches the member only through its binder, for the
    /// authenticated Console human who sent it. Installing it also closes
    /// the Console's member-only send path for every target (the module's
    /// compatibility restriction). Routers already built see it from their
    /// next send.
    pub fn set_console_governed_ingress(
        &self,
        ingress: Arc<dyn crate::console_governed_ingress::ConsoleGovernedIngress>,
    ) {
        self.console_governed_ingress.install(ingress);
    }

    /// The Console send path console schedule fires take: the console router
    /// build installs it, and the schedule host's console schedules runnable
    /// reads it (see `crate::console_schedules`).
    pub(crate) fn console_schedule_doors(
        &self,
    ) -> &crate::console_schedules::ConsoleScheduleDoorSlot {
        &self.console_schedule_doors
    }

    /// Borrow the shared access controller if one was installed.
    pub fn access_controller(&self) -> Option<&crate::access::AccessController> {
        self.access_controller.as_ref()
    }

    /// The runtime's durable decisions: the decision owner of its
    /// persistent state directory (`approval_decisions.sqlite3`), and the
    /// decision ingresses its launch declares. A runtime without a
    /// persistent state directory, or on a host store realm, keeps none.
    pub fn durable_decisions(&self) -> &crate::durable_decisions::RuntimeDecisions {
        &self.durable_decisions
    }

    /// The runtime's durable decision owner. A host composition holds its
    /// own kinds' decisions through it; a runtime that keeps none answers
    /// every call unavailable.
    pub fn decision_owner(&self) -> &meerkat_runtime::decision::DurableDecisionService {
        self.durable_decisions.owner()
    }

    /// Install the runtime's durable decisions. The builder and the stdio
    /// gateway install those of a persistent state directory at their build.
    pub fn set_durable_decisions(&mut self, decisions: crate::durable_decisions::RuntimeDecisions) {
        self.durable_decisions = decisions;
        self.serve_ask_user();
    }

    /// Serve the questions this runtime's members ask a person
    /// (`crate::ask_user`), from the durable decisions and the identity
    /// runtime installed now; a runtime without an identity runtime serves
    /// none, and its members' calls answer that no person can be asked. It
    /// fills the surface the members' `ask_user` tool reads and arms the
    /// driver of the kind's executor, which starts when it has work: at
    /// once when the decision store already holds a set, otherwise at the
    /// first set held. Until then nothing is opened, claimed or read, and
    /// no pass is made. No driver is armed for a runtime that keeps no
    /// durable decisions or on a candidate launch. Called when either part
    /// is installed, whatever the launch's identity policy; a later call
    /// replaces what an earlier one armed.
    pub(crate) fn serve_ask_user(&self) {
        if self.default_mob().identity_first_context.get().is_none() {
            return;
        }
        let surface = crate::ask_user::AskUserSurface::new(
            self.durable_decisions.clone(),
            self.console_schedule_doors.served(),
            self.mob_id(),
        );
        // The composition's own handle of its mob: a back-edge, never its
        // public owner. One sender carries the notices of both kinds: the
        // questions the members ask and the alerts they raise.
        let notices = Arc::new(crate::ask_user::MemberKeyedNotices::new(
            self.default_mob().mob_runtime.clone(),
        ));
        let driver = crate::ask_user::spawn_member_decisions_driver(
            &self.durable_decisions,
            notices.clone(),
            notices,
            crate::durable_decisions::DecisionExecutorDriver::DEFAULT_TICK,
            surface.held_signal(),
        );
        self.default_mob().mob_runtime.ask_user_slot().fill(surface);
        *self
            .ask_user_driver
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = driver;
    }

    /// The slot the members' `ask_user` tool reads (`crate::ask_user`), and
    /// through it the durable decisions the host's question sets are held
    /// in. It is the process's, one for every mob the host serves, and is
    /// read through the default mob's wrapper only because the wrapper
    /// carries the process's part: reading it resolves and loads no mob.
    pub(crate) fn ask_user_slot(&self) -> &crate::ask_user::AskUserSlot {
        self.default_mob().mob_runtime.ask_user_slot()
    }

    /// Stop serving the members' questions: their calls answer that no
    /// person can be asked, and the executor's driver stops. What it left
    /// owed is settled by the next process's first pass.
    pub(crate) fn stop_ask_user(&self) {
        self.default_mob().mob_runtime.ask_user_slot().clear();
        self.ask_user_driver
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
    }

    /// How many passes the driver for members' questions and alerts has
    /// finished, or `None` before it starts. Several decision changes can
    /// share a pass. A change to another kind can also wake this driver.
    pub fn ask_user_driver_passes(&self) -> Option<u64> {
        self.ask_user_driver
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .as_ref()
            .and_then(crate::ask_user::AskUserDriver::passes)
    }

    /// Meta's answer to whether the party that decided a decision may still
    /// do so, for a host's decision executor: `Eligible` while the live
    /// approver map (the access controller's `approvers`) lists the identity
    /// that decided (this runtime's stdio operator, or a person a declared
    /// ingress attests) for the decision's approver id, re-read when the
    /// execution commits; `Refused` once it no longer does, and for operator
    /// evidence whose decider is not this runtime's operator. A runtime
    /// without an access controller has no map and refuses.
    pub fn decision_approver_currentness(
        &self,
    ) -> Arc<dyn meerkat_runtime::decision::DecisionApproverCurrentness> {
        Arc::new(crate::durable_decisions::MapApproverCurrentness::new(
            self.access_controller.clone(),
            self.durable_decisions.realm(),
        ))
    }

    /// Optional topology control-plane policy and durable intent store.
    pub fn topology_controller(&self) -> &crate::topology_control::TopologyController {
        &self.default_mob().topology_controller
    }

    /// Cloneable topology seam for HTTP/RPC routers.
    pub fn topology_runtime_handle(&self) -> crate::topology_control::TopologyRuntimeHandle {
        self.default_mob()
            .topology_runtime_handle(self.mob_runtime())
    }

    /// Replace the topology policy at runtime. Existing additions and
    /// suppression tombstones remain authoritative; disabling hides/denies
    /// mutation rather than silently discarding desired state. The policy
    /// is the host's: the change reaches every mob the host serves, the
    /// mobs beside its default mob included.
    pub fn set_topology_control_policy(
        &self,
        policy: crate::topology_control::TopologyControlPolicy,
    ) -> Result<(), crate::topology_control::TopologyControlError> {
        self.default_mob().topology_controller.set_policy(policy)
    }

    /// Return the persistent metadata adapter — used by the
    /// structural-events subscription to checkpoint its last-projected
    /// cursor. Tests and integration code that need to inspect the
    /// persisted cursor reach through this accessor.
    pub fn persistent_metadata(&self) -> &Arc<dyn PersistentMetadataStore> {
        &self.persistent_metadata
    }

    /// The console audit log the console routers this runtime builds write
    /// and read; `None` when the metadata store keeps no realm documents.
    pub(crate) fn console_audit_log(&self) -> Option<Arc<crate::console_audit::ConsoleAuditLog>> {
        self.console_audit.clone()
    }

    /// The person-addressed attention items the console routers this runtime
    /// builds read (`meta/console/attention`); `None` when the metadata store
    /// keeps no realm documents.
    pub(crate) fn console_attention(
        &self,
    ) -> Option<Arc<crate::console_replies::ConsoleAttention>> {
        self.console_attention.clone()
    }

    /// The host's record of the host facts of the responsibility register:
    /// the decision grants and the successions its operator declared, one
    /// record for all the mobs the host serves. The host's doors change
    /// and read it for the mob a request names.
    pub(crate) fn work_register_declarations(
        &self,
    ) -> Arc<crate::work_register_declaration::WorkRegisterDeclarations> {
        Arc::clone(&self.work_register)
    }

    /// Person-addressed delivery of replies to console requests
    /// ([`crate::console_replies::ConsoleReplies`]): what a host's reply route
    /// calls for a request made on the console. `None` until the runtime's
    /// console projection exists (its first console router is built).
    // No caller outside tests yet: the console's requester reply route, its
    // first caller, removes this allow.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn console_replies(&self) -> Option<crate::console_replies::ConsoleReplies> {
        self.console_projection.get().map(|projection| {
            crate::console_replies::ConsoleReplies::new(
                projection.clone(),
                self.console_attention.clone(),
            )
        })
    }

    /// Replace the label set associated with this mob.
    ///
    /// An empty `labels` map clears the entry. Replacement is wholesale —
    /// existing labels not present in `labels` are dropped. To merge,
    /// read first via [`Self::get_mob_labels`] and combine.
    pub async fn set_mob_labels(&self, labels: BTreeMap<String, String>) {
        self.metadata_table
            .set_labels(MetadataScope::Mob(self.mob_id()), labels)
            .await;
    }

    /// Return the label set associated with this mob, or an empty map.
    pub async fn get_mob_labels(&self) -> BTreeMap<String, String> {
        self.metadata_table
            .get_labels(&MetadataScope::Mob(self.mob_id()))
            .await
    }

    /// Remove the label set associated with this mob.
    pub async fn delete_mob_labels(&self) {
        let _ = self
            .metadata_table
            .delete_labels(&MetadataScope::Mob(self.mob_id()))
            .await;
    }

    /// Replace the label set for `run_id` under this mob.
    pub async fn set_run_labels(&self, run_id: &str, labels: BTreeMap<String, String>) {
        self.metadata_table
            .set_labels(
                MetadataScope::Run(self.mob_id(), run_id.to_string()),
                labels,
            )
            .await;
    }

    /// Return the label set for `run_id` under this mob, or an empty map.
    pub async fn get_run_labels(&self, run_id: &str) -> BTreeMap<String, String> {
        self.metadata_table
            .get_labels(&MetadataScope::Run(self.mob_id(), run_id.to_string()))
            .await
    }

    /// Remove the label set for `run_id` under this mob.
    pub async fn delete_run_labels(&self, run_id: &str) {
        let _ = self
            .metadata_table
            .delete_labels(&MetadataScope::Run(self.mob_id(), run_id.to_string()))
            .await;
    }

    /// Return the underlying event log store if one is configured.
    ///
    /// Used to share the store with sub-handlers (e.g. console RPC) that
    /// don't hold a full `UnifiedRuntime` reference.
    pub fn event_log_store(&self) -> Option<std::sync::Arc<dyn event_log::EventLogStore>> {
        self.event_log
            .as_ref()
            .map(event_log::EventLogHandle::store)
    }

    pub fn console_log_store(&self) -> Arc<dyn ConsoleLogStore> {
        self.console_log_store.clone()
    }

    pub fn set_console_log_store(&mut self, store: Arc<dyn ConsoleLogStore>) {
        // The table of the other mobs' entries removes what the log keeps
        // under a mob's id before a mob is created under it: it asks the
        // store the runtime holds now.
        self.other_mobs().console_log_store_set(Arc::clone(&store));
        self.console_log_store = store;
        if let Some(projection) = self.console_projection.take() {
            // The registrations of the other mobs' console events with the
            // replaced projection end with it; the next one gets them again.
            self.other_mobs().console_projection_replaced();
            projection.unregister_runtime("default");
        }
        // The console schedules' send path holds the replaced projection;
        // the next console router build installs one over the new store.
        self.console_schedule_doors.clear();
    }

    /// The retention this runtime declares for its console log, if any.
    pub fn console_log_retention(&self) -> Option<crate::console_aggregator::ConsoleLogRetention> {
        self.console_log_retention
    }

    /// Declare how long this runtime's console log keeps the frames
    /// retention removes (see
    /// [`ConsoleLogRetention`](crate::console_aggregator::ConsoleLogRetention)):
    /// the console projection removes older removable frames from the old
    /// end of the log, at its start and then every hour. A runtime that
    /// declares none keeps every frame. A candidate launch removes nothing:
    /// it reads the old end of the log once and logs how many frames the
    /// first step of the authoritative launch's run will remove.
    ///
    /// Refused when the console log store the runtime holds cannot remove
    /// frames by age
    /// ([`ConsoleLogStore::supports_removal_by_age`]), and when the console
    /// projection is built and declares another retention. A host that sets
    /// its own console log store ([`Self::set_console_log_store`]) sets it
    /// first: a store set afterwards that cannot remove frames by age leaves
    /// the declaration without effect, which the runtime logs as an error
    /// when it builds the console projection.
    pub fn set_console_log_retention(
        &mut self,
        retention: crate::console_aggregator::ConsoleLogRetention,
    ) -> crate::console_aggregator::ConsoleLogResult<()> {
        if !self.console_log_store.supports_removal_by_age() {
            return Err(std::io::Error::other(
                "the console log store does not remove frames by age: a retention cannot be \
                 declared over it",
            )
            .into());
        }
        if let Some(projection) = self.console_projection.get() {
            projection.declare_log_retention(retention, self.console_log_retention_mode())?;
            projection.spawn_log_retention_runs();
        }
        self.console_log_retention = Some(retention);
        Ok(())
    }

    /// Whether this launch's retention runs remove: a candidate launch
    /// counts and removes nothing.
    fn console_log_retention_mode(&self) -> crate::console_aggregator::ConsoleLogRetentionMode {
        if self.speaks_for_composition() {
            crate::console_aggregator::ConsoleLogRetentionMode::Remove
        } else {
            crate::console_aggregator::ConsoleLogRetentionMode::CensusOnly
        }
    }

    /// Query structural mob events from the meerkat ledger.
    ///
    /// Returns events filtered by [`EventQuery`] in cursor-ascending
    /// order. `EventQuery::after_seq` acts as the pagination cursor: the
    /// caller passes the highest `cursor` seen so far to receive only
    /// strictly-newer events. Without `after_seq` the call returns the
    /// **latest** matching events up to `limit` (default 256), scanning
    /// the ledger backwards from `latest_cursor`.
    ///
    /// Errors propagate the typed [`mob_events::MobEventsQueryError`]
    /// so the JSON-RPC handler can surface `StaleEventCursor` as code
    /// `-32010`.
    pub async fn query_mob_events(
        &self,
        query: &EventQuery,
    ) -> Result<Vec<MobStructuralEventEnvelope>, mob_events::MobEventsQueryError> {
        self.default_mob().query_mob_events(query).await
    }

    /// Subscribe to live structural mob events. Returns a broadcast
    /// receiver that yields each newly-projected envelope. The receiver
    /// will report `RecvError::Lagged` if it falls behind the in-memory
    /// channel cap.
    pub fn subscribe_mob_events(
        &self,
    ) -> tokio::sync::broadcast::Receiver<MobStructuralEventEnvelope> {
        self.default_mob().mob_events.subscribe()
    }

    /// Record a lifecycle event of the launch mob's identity `identity` in
    /// the host's console events. Test builds only: a request door records
    /// in the console events of the mob a request names
    /// ([`ConsoleEventStore::of_mob`]).
    #[cfg(test)]
    pub(crate) async fn record_console_lifecycle(
        &self,
        identity: &str,
        event_type: &str,
        data: serde_json::Value,
    ) {
        self.console_events
            .record_lifecycle(identity, event_type, data)
            .await;
    }

    /// Reserve an interaction of the launch mob's identity `identity` in
    /// the host's console events. Every key of that store is an identity
    /// name, and an identity is a name inside one mob: the console events of
    /// any other mob are a store of their own
    /// (`ConsoleEventStore::of_mob`), which this does not reach.
    pub async fn reserve_identity_interaction(
        &self,
        identity: &str,
        runtime_member_id: Option<&str>,
        interaction_id: &str,
        origin: &str,
        content: serde_json::Value,
    ) -> Result<(), &'static str> {
        self.console_events
            .reserve_interaction_value(identity, runtime_member_id, interaction_id, origin, content)
            .await
    }

    /// Project `event` into the launch mob's console events, as the drain
    /// does for an event of the launch selection.
    #[cfg(test)]
    pub(crate) async fn project_console_event_from_unified(
        &self,
        event: &EventEnvelope<UnifiedEvent>,
    ) {
        self.console_events.project_unified_event(event).await;
    }

    /// The console events a forwarded member event is projected into, by
    /// the event selection it belongs to: the launch mob's for the launch
    /// selection, as on a host of one mob; for an event of a mob of the
    /// host other than the launch mob, that mob's own, as the host holds
    /// the mob now and only when the event came from that very mob
    /// (`incarnation`; see `mob_entries`); none for an event of a mob below
    /// such a mob, which no console registration speaks for. So an agent's
    /// run in one mob is never read as the run of an agent of the same
    /// name in another.
    pub(crate) fn console_events_of_selection(
        &self,
        selection: &EventSelection,
        incarnation: Option<meerkat_core::service::MobIncarnationId>,
    ) -> Option<ConsoleEventStore> {
        match (selection.second_host_mob(), selection.row_mob()) {
            (Some(mob_id), _) => self
                .other_mobs()
                .console_events_of_event(mob_id, incarnation),
            (None, Some(_below_a_second_mob)) => None,
            (None, None) => Some(self.console_events.clone()),
        }
    }

    /// Fire an error event to the registered hook, if any.
    /// Truly fire-and-forget — spawns a detached task so slow hooks
    /// (HTTP to Slack, PagerDuty) never block the runtime operation.
    pub(crate) fn fire_error(&self, event: ErrorEvent) {
        fire_error_hook(&self.error_hook, event);
    }

    /// Fire [`ErrorEvent`]s through this runtime's error hook from a
    /// component that outlives no runtime borrow (the mob announcement
    /// owner): the hook installed when each fires is the one used.
    pub(crate) fn error_sink(&self) -> crate::mob_announcements::ErrorSink {
        let slot = Arc::clone(&self.error_hook);
        Arc::new(move |event| fire_error_hook(&slot, event))
    }

    /// The forwarder of member events, which is the process's, and the
    /// monitor of `identity_plane`'s identity streams, which is that mob's:
    /// its entry holds the monitor's task.
    fn create_event_ingress(
        mob_handle: MobHandle,
        agent_mob_mcp_state: Option<Arc<meerkat_mob_mcp::MobMcpState>>,
        mob_events: MobEventsStore,
        identity_plane: crate::mob_handle_runtime::MobIdentityPlane,
        completion_ledger: Arc<HealthCompletionLedger>,
        identity_binding_changes: tokio::sync::watch::Receiver<u64>,
        hosted_mobs: std::sync::Weak<mob_entries::MobEntries>,
    ) -> (
        MobEventIngress,
        JoinHandle<()>,
        HostMemberEvents,
        Arc<Notify>,
    ) {
        // Keep forwarding bounded to avoid unbounded memory growth under sustained ingress.
        let (event_tx, event_rx) = tokio::sync::mpsc::channel(256);
        let (host_event_tx, host_event_rx) = tokio::sync::mpsc::channel(HostMemberEvents::QUEUE);
        // Identity lifecycle repair must remain live even when an embedding
        // application does not drain the bounded console/event channel.
        // A dedicated subscription monitor drains its streams independently
        // and owns only permanent-loss detection; the ordinary forwarder
        // retains lossless backpressure for user-visible events.
        let identity_stream_health_task = tokio::spawn(run_identity_stream_health_monitor(
            mob_handle.clone(),
            agent_mob_mcp_state.clone(),
            identity_plane,
            completion_ledger,
            identity_binding_changes,
        ));
        let first_text_ready = Arc::new(Notify::new());
        let task = tokio::spawn(run_resilient_mob_agent_event_forwarder(
            mob_handle,
            agent_mob_mcp_state,
            event_tx,
            mob_events,
            hosted_mobs,
            host_event_rx,
            Arc::clone(&first_text_ready),
        ));
        (
            MobEventIngress::Forwarder(MobEventForwarder { event_rx, task }),
            identity_stream_health_task,
            HostMemberEvents(host_event_tx),
            first_text_ready,
        )
    }

    /// Where the host hands the forwarder its own events about a member of a
    /// mob it serves.
    pub(crate) fn host_member_events(&self) -> HostMemberEvents {
        self.host_member_events.clone()
    }

    /// Test seam: replace the live ingress with a caller-owned channel so
    /// tests can push forwarded member events through the real drain path.
    #[cfg(test)]
    async fn install_test_event_ingress(&self) -> Sender<ForwardedMemberEvent> {
        let (event_tx, event_rx) = tokio::sync::mpsc::channel(16);
        let replaced = self
            .mob_event_ingress
            .lock()
            .await
            .replace(MobEventIngress::Forwarder(MobEventForwarder {
                event_rx,
                task: tokio::spawn(async {}),
            }));
        let replaced_health = self
            .default_mob()
            .identity_stream_health_task
            .lock()
            .await
            .replace(tokio::spawn(async {}));
        if let Some(MobEventIngress::Forwarder(forwarder)) = replaced {
            forwarder.task.abort();
            // Settle the aborted task's drop before the test takes over.
            let _ = forwarder.task.await;
        }
        if let Some(health_task) = replaced_health {
            health_task.abort();
            let _ = health_task.await;
        }
        event_tx
    }

    #[cfg(test)]
    pub(crate) async fn install_test_console_event_ingress(&self) -> TestConsoleEventIngress {
        TestConsoleEventIngress(self.install_test_event_ingress().await)
    }

    async fn rollback_mob_runtime(
        mob_runtime: MobRuntime,
        startup_error: UnifiedRuntimeBootstrapError,
    ) -> Result<Self, UnifiedRuntimeBootstrapError> {
        // A candidate launch's rollback leaves the store as it found it.
        match mob_runtime.stop_after_failed_startup().await {
            Ok(_report) => Err(startup_error),
            Err(err) => Err(UnifiedRuntimeBootstrapError::ModuleStartupRollbackFailed {
                startup_error: Box::new(startup_error),
                rollback_error: MobRuntimeError::from(err),
            }),
        }
    }
}

// The trailing `Option<Arc<str>>` is the member's durable identity label,
// present only for identity-first owned members of the primary mob. The
// identity health monitor needs it to attribute a run completion to the
// durable identity; the console forwarder ignores it.
type TaggedAgentEvent = (
    AgentRuntimeId,
    FenceToken,
    ProfileName,
    meerkat_core::event::EventEnvelope<AgentEvent>,
    Option<Arc<str>>,
    // Sequence space of the stream the envelope came from.
    Option<meerkat_core::comms::SessionEventEpoch>,
);

/// The event selection a forwarded member event belongs to: which request
/// of `meta/events/subscribe` and `meta/query_events` is answered it.
///
/// A request that names no mob is answered the launch selection; a request
/// that names a mob of the host other than the launch mob is answered that
/// mob's own members' events. A host of one mob has the launch selection
/// only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EventSelection {
    /// The launch mob's own events and the events of every mob below it (a
    /// mob its member created, and a mob a member of such a mob created),
    /// as on a host of one mob.
    Launch,
    /// The events of the members of a mob of the host other than the launch
    /// mob: a mob a request can name.
    HostMob(MobId),
    /// The events of a mob below such a mob: a mob its member created, and
    /// every mob below that one. They are answered to no request: not to
    /// one that names no mob (they are not the launch mob's), and not to
    /// one that names the mob of the host above them (a named mob selects
    /// its own members). So are the events of a member-created mob that
    /// cannot be read as a mob below the launch mob, on a host that serves
    /// another mob: one whose creation record cannot be read, and one whose
    /// creating mob is gone and was never read. The id is the mob's own.
    Unselected(MobId),
}

/// What a pass of the member event forwarder knows of one mob, for the
/// selection of that mob's events: a mob the pass followed, or a mob the
/// set knows and has not loaded (it has no events now; the mobs below it
/// are read through it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FollowedMob {
    pub(crate) mob_id: MobId,
    /// Whether a request can name the mob as a mob of the host other than
    /// the launch mob.
    pub(crate) served: bool,
    pub(crate) created_by: CreatedBy,
}

impl FollowedMob {
    /// The mobs of `dormant` (the mobs a set knows and has not loaded) that
    /// a pass did not follow, each with the mob of the member that created
    /// it as `dormant_creation` (what the set's records keep of their
    /// creation) says: `Ok(None)` for a mob no member created, and an
    /// error for a mob whose creation the set has not read. The launch mob
    /// is left out.
    pub(crate) fn not_loaded(
        launch: &MobId,
        followed: &[FollowedMob],
        dormant: &[MobId],
        dormant_creation: &BTreeMap<MobId, meerkat_mob::MobProvenance>,
    ) -> Vec<(MobId, Result<Option<MobId>, ()>)> {
        dormant
            .iter()
            .filter(|mob_id| {
                *mob_id != launch && !followed.iter().any(|mob| &mob.mob_id == *mob_id)
            })
            .map(|mob_id| {
                let creating_mob = match dormant_creation.get(mob_id) {
                    Some(provenance) => {
                        CreatedBy::creating_mob(provenance).map(Option::<&MobId>::cloned)
                    }
                    None => Err(()),
                };
                (mob_id.clone(), creating_mob)
            })
            .collect()
    }

    /// The mobs on the lines of the followed mobs whose creation the set
    /// has not read: for each followed mob a member created, the first mob
    /// above it, from mob to creating mob through the mobs of `dormant`
    /// (the mobs a set knows and has not loaded) as `dormant_creation`
    /// names them, that `dormant_creation` has no record of. A line ends at
    /// the launch mob, at a mob the pass followed (it has a line of its
    /// own), at a mob no member created and at a mob the set does not know
    /// as not loaded. Each mob is named once, and nothing off a followed
    /// mob's line is named: these are the records a pass asks the set to
    /// read, one level of every line at a time.
    pub(crate) fn unread_on_the_lines(
        launch: &MobId,
        followed: &[FollowedMob],
        dormant: &[MobId],
        dormant_creation: &BTreeMap<MobId, meerkat_mob::MobProvenance>,
    ) -> Vec<MobId> {
        let mut unread: Vec<MobId> = Vec::new();
        for mob in followed {
            let CreatedBy::MemberOf {
                mob_id: creating_mob,
                ..
            } = &mob.created_by
            else {
                continue;
            };
            let mut above = creating_mob;
            // A line is no longer than the mobs the set knows: records that
            // name each other in a ring end here.
            for _ in 0..=dormant.len() {
                if above == launch
                    || followed.iter().any(|mob| &mob.mob_id == above)
                    || !dormant.contains(above)
                {
                    break;
                }
                let Some(provenance) = dormant_creation.get(above) else {
                    if !unread.contains(above) {
                        unread.push(above.clone());
                    }
                    break;
                };
                // A line also ends at a record of a kind that is not named:
                // nothing above it can be read.
                let Ok(Some(next)) = CreatedBy::creating_mob(provenance) else {
                    break;
                };
                above = next;
            }
        }
        unread
    }
}

/// Who created a mob the forwarder follows, as its creation record says:
/// the mob set records the direct parent of a mob a member created and no
/// further ancestor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CreatedBy {
    /// The host, a session that is no member's, or a record from before a
    /// create recorded its creator.
    NoMember,
    /// A member of the mob `mob_id`; `served` says whether a request can
    /// name that mob as a mob of the host other than the launch mob.
    MemberOf { mob_id: MobId, served: bool },
    /// The creation record could not be read.
    Unread,
}

impl CreatedBy {
    /// The mob of the member that created a mob whose creation record is
    /// `provenance`, and `Ok(None)` for a mob no member created. This is
    /// the one place the event forwarder tells a mob a member created (a
    /// create for a member's session, or a member's own create) from a mob
    /// no member created: one the host created, one a session created that
    /// no roster named, one more than one roster named, and one whose
    /// creation was never recorded. The record names the direct parent and
    /// no further ancestor.
    ///
    /// The kinds of a creation grow with later builds. A record of a kind
    /// this classifier does not name is an error: it is read as a record
    /// that could not be read, so its mob is of no selection, and never as
    /// "no member created".
    pub(crate) fn creating_mob(
        provenance: &meerkat_mob::MobProvenance,
    ) -> Result<Option<&MobId>, ()> {
        match provenance {
            meerkat_mob::MobProvenance::Member { parent_mob_id, .. }
            | meerkat_mob::MobProvenance::OperatorMember { parent_mob_id, .. } => {
                Ok(Some(parent_mob_id))
            }
            meerkat_mob::MobProvenance::Host => Ok(None),
            another if mob_entries::another_created(another) => Ok(None),
            _ => Err(()),
        }
    }

    /// How a pass reads a mob no member created that the host's table did
    /// not answer for as a mob it serves. `a_request_can_name_it` is what
    /// the table said, `None` when it could not say (the mob set's list or
    /// the mob's creation record could not be read): such a mob is read as
    /// one whose creation could not be read, so it is of no selection and
    /// not the launch's.
    pub(crate) fn by_no_member(a_request_can_name_it: Option<bool>) -> Self {
        match a_request_can_name_it {
            Some(_) => Self::NoMember,
            None => Self::Unread,
        }
    }

    /// How a pass reads a mob a member of `creating_mob` created.
    /// `a_request_can_name_it` is what the host's table said of the
    /// creating mob (no for the launch mob), `None` when it could not say:
    /// the creating mob is then taken for one a request can name, so the
    /// mob is of no selection and not the launch's.
    pub(crate) fn by_a_member_of(creating_mob: MobId, a_request_can_name_it: Option<bool>) -> Self {
        Self::MemberOf {
            mob_id: creating_mob,
            served: a_request_can_name_it.unwrap_or(true),
        }
    }
}

impl EventSelection {
    /// The mob of the host other than the launch mob whose members' event
    /// this is; `None` for every other event.
    pub(crate) fn second_host_mob(&self) -> Option<&MobId> {
        match self {
            Self::HostMob(mob_id) => Some(mob_id),
            Self::Launch | Self::Unselected(_) => None,
        }
    }

    /// The mob an event log row of this event names: the event's own mob
    /// when the event is not of the launch selection, so that no query of
    /// the launch selection is answered it. `None` for the launch
    /// selection, whose rows name no mob, as on a host of one mob.
    pub(crate) fn row_mob(&self) -> Option<&MobId> {
        match self {
            Self::HostMob(mob_id) | Self::Unselected(mob_id) => Some(mob_id),
            Self::Launch => None,
        }
    }

    /// Whether a pass has nothing to read: the table lists no mob beside
    /// the launch mob, and nothing but launch selections is kept of the
    /// mobs earlier passes read. Every event is then of the launch
    /// selection, as on a host of one mob. A host that served another mob
    /// keeps reading while it keeps a mob that is not of the launch
    /// selection: a mob below a destroyed mob of the host stays in no
    /// selection.
    pub(crate) fn a_pass_reads_nothing(
        another_mob_is_listed: bool,
        kept: &HashMap<String, EventSelection>,
    ) -> bool {
        !another_mob_is_listed && kept.values().all(|selection| *selection == Self::Launch)
    }

    /// Whether the host lists a mob beside the launch mob, for
    /// [`Self::a_pass_reads_nothing`]. `read` is what the table said,
    /// `None` when it does not know (the mob set's inventory could not be
    /// read, or the set knows a mob it has not loaded and has not read):
    /// that is not taken for "none", so the pass reads and what it cannot
    /// read is of no selection.
    pub(crate) fn another_mob_is_listed(read: Option<bool>) -> bool {
        read.unwrap_or(true)
    }

    /// Whether a request can name a mob the set has not loaded, by what
    /// the set's record keeps of its creation: yes for a mob the host
    /// created, while the table answers requests; no for a mob another
    /// created (a member, a session, a caller several rosters named, a
    /// creation that was never recorded); `None` while the record is not
    /// read, and for a record of a kind this classifier does not name (the
    /// kinds grow with later builds): such a mob may be the host's. No
    /// store is opened for the answer.
    pub(crate) fn named_by_the_records(
        creation: Option<&meerkat_mob::MobProvenance>,
        the_table_answers: bool,
    ) -> Option<bool> {
        match creation {
            Some(meerkat_mob::MobProvenance::Host) => Some(the_table_answers),
            Some(another) if mob_entries::another_created(another) => Some(false),
            Some(_) | None => None,
        }
    }

    /// The selection of a mob no pass read. While the passes read it is no
    /// selection: what is not known is never the launch's. While the last
    /// pass knew that the host lists no other mob and keeps nothing of one,
    /// every event is the launch selection, as on a host of one mob.
    pub(crate) fn of_a_mob_no_pass_read(the_passes_read: bool, mob_id: &str) -> Self {
        if the_passes_read {
            Self::Unselected(MobId::from(mob_id))
        } else {
            Self::Launch
        }
    }

    /// Whether a mob a pass meets on a closing table, where nothing can be
    /// read, is of no selection. For selections no pass has decided for
    /// yet: always, whatever the table says of the host (they know nothing
    /// of it, and what the table knows starts anew at a start). Else: on a
    /// host that ever held another mob, unless the last pass that decided
    /// followed the mob (it keeps what that pass knew of it).
    pub(crate) fn first_met_on_a_closing_table_is_unselected(
        a_pass_decided: bool,
        hosted_another_mob: bool,
        followed_at_the_last_pass: bool,
    ) -> bool {
        !a_pass_decided || (hosted_another_mob && !followed_at_the_last_pass)
    }

    /// The selection of the events of each mob one pass followed, on a
    /// host that serves, or served, a mob beside the launch mob `launch`:
    ///
    /// - a mob a request can name is its own selection;
    /// - a mob a member created is what the mob of that member is: of the
    ///   launch selection below the launch mob, and of no selection below
    ///   a mob a request can name. The rule is applied until nothing
    ///   changes, so it reaches every mob below, however deep;
    /// - a member-created mob whose creating mob the pass did not follow is
    ///   what `earlier` passes read of that mob, and of no selection when
    ///   none read it as the launch selection (after a restart nothing was
    ///   read yet);
    /// - a mob whose creation record could not be read is of no selection;
    /// - every other mob (one no member created) is of the launch
    ///   selection.
    ///
    /// The launch mob itself is in no answer: its events are the launch
    /// selection always.
    pub(crate) fn of_a_pass(
        launch: &MobId,
        followed: &[FollowedMob],
        earlier: &HashMap<String, EventSelection>,
    ) -> HashMap<String, EventSelection> {
        let followed_ids: HashSet<&str> = followed.iter().map(|mob| mob.mob_id.as_str()).collect();
        let mut read: HashMap<String, EventSelection> = HashMap::new();
        // The mobs whose selection is their creating mob's, which is not
        // read yet: each with that mob's id.
        let mut waiting: Vec<(&MobId, &MobId)> = Vec::new();
        for mob in followed {
            if &mob.mob_id == launch {
                continue;
            }
            let selection = if mob.served {
                Self::HostMob(mob.mob_id.clone())
            } else {
                match &mob.created_by {
                    CreatedBy::NoMember => Self::Launch,
                    CreatedBy::Unread => Self::Unselected(mob.mob_id.clone()),
                    CreatedBy::MemberOf { mob_id, .. } if mob_id == launch => Self::Launch,
                    CreatedBy::MemberOf { served: true, .. } => {
                        Self::Unselected(mob.mob_id.clone())
                    }
                    CreatedBy::MemberOf { mob_id, .. } => {
                        waiting.push((&mob.mob_id, mob_id));
                        continue;
                    }
                }
            };
            read.insert(mob.mob_id.to_string(), selection);
        }
        loop {
            let waited = waiting.len();
            waiting.retain(|(mob_id, creating_mob)| {
                let of_the_launch_selection = match read.get(creating_mob.as_str()) {
                    Some(selection) => *selection == Self::Launch,
                    // Followed by this pass and not read yet: wait for it.
                    None if followed_ids.contains(creating_mob.as_str()) => return true,
                    // Not followed: what an earlier pass read of it, and
                    // not the launch selection when none did.
                    None => earlier.get(creating_mob.as_str()) == Some(&Self::Launch),
                };
                let selection = if of_the_launch_selection {
                    Self::Launch
                } else {
                    Self::Unselected((*mob_id).clone())
                };
                read.insert(mob_id.to_string(), selection);
                false
            });
            if waiting.len() == waited {
                break;
            }
        }
        // Creation records that name each other in a ring cannot be: such
        // mobs are below no mob that was read, so they are of no selection.
        for (mob_id, _) in waiting {
            read.insert(mob_id.to_string(), Self::Unselected(mob_id.clone()));
        }
        read
    }
}

/// Per-event context, including the id and incarnation of
/// the mob the stream was attached to. A stream belongs to one mob for its
/// whole life, so an event that is still on its way when a later mob takes
/// the id is the earlier mob's. `incarnation` is none for a stream attached
/// without its mob's handle, as a test's is.
#[derive(Clone, Debug)]
struct StreamEventContext {
    mob_id: String,
    incarnation: Option<meerkat_core::service::MobIncarnationId>,
    first_text: bool,
}

impl StreamEventContext {
    async fn enqueue(
        &self,
        tx: &Sender<ForwardedMemberEvent>,
        first_text_ready: &Notify,
        mut event: ForwardedMemberEvent,
    ) -> Result<(), tokio::sync::mpsc::error::SendError<ForwardedMemberEvent>> {
        event.mob_incarnation = self.incarnation;
        enqueue_forwarded_member_event(tx, first_text_ready, event, self.first_text).await
    }
}

async fn enqueue_forwarded_member_event(
    tx: &Sender<ForwardedMemberEvent>,
    first_text_ready: &Notify,
    event: ForwardedMemberEvent,
    first_text: bool,
) -> Result<(), tokio::sync::mpsc::error::SendError<ForwardedMemberEvent>> {
    tx.send(event).await?;
    // A full router can block the sole forwarder before it even sees the
    // first text. Wake for the admitted backlog too. In both cases notify
    // only after admission and leave the FIFO and log reservations intact.
    if first_text || tx.capacity() == 0 {
        first_text_ready.notify_one();
    }
    Ok(())
}

enum ForwardedAgentEvent {
    /// One event of a member's stream, with the mob the stream is of.
    Event(Box<TaggedAgentEvent>, StreamEventContext),
    /// The stream ended. Carries the key it was tracked under at that moment
    /// and its attachment generation, so a superseded stream ending cannot
    /// untrack the stream that replaced it under the same key.
    Closed(TrackedAgentEventStream, u64),
    /// The reconciler stopped waiting for a revoked predecessor actor's
    /// stream after [`PREDECESSOR_DRAIN_DEADLINE`] and cut it off. Yielded in
    /// stream order, after the last event forwarded from it and before its
    /// `Closed`, so the console learns of the gap before any successor event.
    Abandoned {
        key: TrackedAgentEventStream,
        session_id: meerkat_core::types::SessionId,
        generation: u64,
        /// The incarnation of the mob the stream was attached to, as its
        /// events carry it: the marker is that mob's.
        mob_incarnation: Option<meerkat_core::service::MobIncarnationId>,
    },
}

/// How long a revoked predecessor actor's still-open stream may hold back
/// its member's next attachment. The stream normally closes right after the
/// actor is removed, but only once the actor's task exits: a discard does not
/// interrupt a turn stuck in a tool or provider call. Past the deadline the
/// predecessor's stream is cut off with an explicit
/// [`ForwarderStreamGap::PredecessorStreamAbandoned`] marker and the member's
/// successor attaches.
const PREDECESSOR_DRAIN_DEADLINE: Duration = Duration::from_secs(10);

/// A gap the console forwarder itself introduced into a member's timeline,
/// surfaced as a `stream_truncated` frame (the console's typed gap: it ends
/// inherited run lineage and triggers a committed-history refresh).
#[derive(Debug, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ForwarderStreamGap {
    /// A revoked predecessor actor's stream stayed open past
    /// [`PREDECESSOR_DRAIN_DEADLINE`]; whatever it published afterwards is
    /// not on the live timeline.
    PredecessorStreamAbandoned { drain_deadline_ms: u64 },
}

fn predecessor_stream_gap_event(
    key: &TrackedAgentEventStream,
    session_id: &meerkat_core::types::SessionId,
    generation: u64,
) -> ForwardedMemberEvent {
    let timestamp_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default();
    let gap = ForwarderStreamGap::PredecessorStreamAbandoned {
        drain_deadline_ms: u64::try_from(PREDECESSOR_DRAIN_DEADLINE.as_millis())
            .unwrap_or(u64::MAX),
    };
    ForwardedMemberEvent {
        envelope: EventEnvelope {
            event_id: format!("evt-agent-gap-{session_id}-{timestamp_ms}-{generation}"),
            source: "agent".to_string(),
            timestamp_ms,
            event: UnifiedEvent::Agent {
                agent_id: crate::member_comms_id::runtime_event_alias(&key.runtime_id),
                event_type: "stream_truncated".to_string(),
                payload: Some(json!({
                    "reason": gap,
                    "session_id": session_id,
                })),
            },
        },
        alert: None,
        // The forwarder sets the selection and the incarnation of the
        // stream's mob.
        selection: EventSelection::Launch,
        mob_incarnation: None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct TrackedAgentEventStream {
    mob_id: String,
    /// Trusted durable identity stamped by the identity-first spawn bridge.
    /// Ordinary/child mobs do not carry this label and are never handed to
    /// the primary identity authority.
    durable_identity: Option<String>,
    /// Concrete roster identity used to subscribe to Meerkat events.
    member_identity: AgentIdentity,
    runtime_id: AgentRuntimeId,
    fence_token: FenceToken,
}
type TaggedAgentEventStream = BoxStream<'static, ForwardedAgentEvent>;

/// Every member event stream a reconciler has attached.
#[derive(Default)]
struct AttachedStreams {
    /// The attachment serving each current roster binding.
    current: HashMap<TrackedAgentEventStream, StreamAttachment>,
    /// Streams of known actor incarnations (the console forwarder's
    /// subscriptions name theirs) whose binding left the roster while they
    /// are still open, by attachment generation. A live one is re-keyed when its member is
    /// rebound onto the same actor; a revoked one is a predecessor still
    /// draining, and holds back its member's next attachment until it closes.
    departed: HashMap<u64, DepartedStream>,
    /// Event ids each member's streams already forwarded (console forwarder
    /// only). A replaying subscription can overlap what an earlier stream of
    /// the same member forwarded; those envelopes are not repeated.
    forwarded: HashMap<MemberStreamOwner, Arc<std::sync::Mutex<ForwardedEventIds>>>,
}

/// Most recent event ids remembered per member: meerkat's per-actor replay
/// window (1024 envelopes) with headroom.
const FORWARDED_EVENT_ID_WINDOW: usize = 2048;

/// A bounded window of the event ids one member's streams forwarded. The
/// agent memory observer keeps one per member too, for the same replays.
#[derive(Default)]
pub(crate) struct ForwardedEventIds {
    order: std::collections::VecDeque<uuid::Uuid>,
    seen: HashSet<uuid::Uuid>,
}

impl ForwardedEventIds {
    /// Record `event_id`; `false` when it was already forwarded.
    pub(crate) fn first_sighting(&mut self, event_id: uuid::Uuid) -> bool {
        if !self.seen.insert(event_id) {
            return false;
        }
        self.order.push_back(event_id);
        while self.order.len() > FORWARDED_EVENT_ID_WINDOW {
            if let Some(evicted) = self.order.pop_front() {
                self.seen.remove(&evicted);
            }
        }
        true
    }
}

struct DepartedStream {
    owner: MemberStreamOwner,
    actor: meerkat_session::LiveSessionActorWitness,
    attachment: StreamAttachment,
}

/// The member a stream serves, across rebindings of that member.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct MemberStreamOwner {
    mob_id: String,
    member_identity: AgentIdentity,
}

impl MemberStreamOwner {
    fn of(key: &TrackedAgentEventStream) -> Self {
        Self {
            mob_id: key.mob_id.clone(),
            member_identity: key.member_identity.clone(),
        }
    }
}

impl AttachedStreams {
    /// The mobs that have a stream attached: those of the current bindings
    /// and those of the streams whose binding left the roster while they
    /// are still open.
    fn mobs_with_a_stream(&self) -> HashSet<String> {
        self.current
            .keys()
            .map(|key| key.mob_id.clone())
            .chain(
                self.departed
                    .values()
                    .map(|departed| departed.owner.mob_id.clone()),
            )
            .collect()
    }

    /// Record a stream's close. Returns whether it was the attachment
    /// serving `key`: a superseded stream (re-keyed away, or a departed
    /// predecessor) closing never untracks what serves the key now.
    fn close(&mut self, key: &TrackedAgentEventStream, generation: u64) -> bool {
        self.departed.remove(&generation);
        if self
            .current
            .get(key)
            .is_some_and(|attachment| attachment.generation == generation)
        {
            self.current.remove(key);
            true
        } else {
            false
        }
    }

    /// Stop serving a binding that left the roster. A stream of a known
    /// actor stays accounted for until it closes; an ordinary subscription's
    /// actor is unknown, so it simply ages out, unless `cut_unknown_actor`
    /// asks to cut it off: the identity health monitor does, because a Core
    /// fence rotation re-keys the binding, the monitor opens a fresh
    /// subscription to the same actor, and the aging one would count every
    /// completion a second time.
    fn depart(&mut self, key: &TrackedAgentEventStream, cut_unknown_actor: bool) {
        let Some(attachment) = self.current.remove(key) else {
            return;
        };
        if attachment.actor.is_none() && cut_unknown_actor {
            attachment.abort.abort();
            return;
        }
        if let Some(actor) = attachment.actor.clone() {
            self.departed.insert(
                attachment.generation,
                DepartedStream {
                    owner: MemberStreamOwner::of(key),
                    actor,
                    attachment,
                },
            );
        }
    }

    /// Whether a predecessor stream still holds back `owner`'s next
    /// attachment: a departed stream whose actor was revoked, or whose live
    /// actor serves a different session than the member is bound to now (a
    /// rebind that lands before the old actor's revocation). Its remaining
    /// events must reach the console before any successor's, or a
    /// predecessor delta could inherit the successor run's lineage.
    ///
    /// Bounded: a predecessor held for [`PREDECESSOR_DRAIN_DEADLINE`] is cut
    /// off (see [`StreamAttachment::hold`]). Until its `Closed` arrives the
    /// member stays held, so the gap marker still precedes the successor.
    fn predecessor_draining(
        &mut self,
        owner: &MemberStreamOwner,
        bound_session: Option<&meerkat_core::types::SessionId>,
        now: tokio::time::Instant,
    ) -> bool {
        let mut draining = false;
        for departed in self.departed.values_mut() {
            if departed.owner != *owner {
                continue;
            }
            let predecessor = !departed.actor.is_live()
                || bound_session
                    .is_some_and(|session_id| departed.actor.session_id() != session_id);
            if predecessor {
                departed.attachment.hold(now);
                draining = true;
            }
        }
        draining
    }

    /// The departed stream of `owner`'s live actor for `session_id`, if any.
    fn live_departed_for(
        &self,
        owner: &MemberStreamOwner,
        session_id: &meerkat_core::types::SessionId,
    ) -> Option<u64> {
        self.departed
            .iter()
            .find(|(_, departed)| {
                departed.owner == *owner
                    && departed.actor.is_live()
                    && departed.actor.session_id() == session_id
            })
            .map(|(generation, _)| *generation)
    }

    /// The forwarded-event window shared by `owner`'s streams.
    fn forwarded_for(
        &mut self,
        owner: &MemberStreamOwner,
    ) -> Arc<std::sync::Mutex<ForwardedEventIds>> {
        Arc::clone(self.forwarded.entry(owner.clone()).or_default())
    }

    /// Forget the forwarded-event windows of members that left the roster
    /// and hold no open stream.
    fn retain_forwarded_for(&mut self, roster: &HashSet<TrackedAgentEventStream>) {
        let Self {
            current,
            departed,
            forwarded,
        } = self;
        forwarded.retain(|owner, _| {
            roster
                .iter()
                .any(|key| MemberStreamOwner::of(key) == *owner)
                || current
                    .keys()
                    .any(|key| MemberStreamOwner::of(key) == *owner)
                || departed.values().any(|departed| departed.owner == *owner)
        });
    }

    fn holds_departed(&self, owner: &MemberStreamOwner) -> bool {
        self.departed
            .values()
            .any(|departed| departed.owner == *owner)
    }

    /// When the earliest held predecessor reaches its drain deadline.
    fn earliest_drain_deadline(&self) -> Option<tokio::time::Instant> {
        self.current
            .values()
            .chain(self.departed.values().map(|departed| &departed.attachment))
            .filter_map(StreamAttachment::drain_deadline)
            .min()
    }
}

/// The earliest instant the reconciler must run again on its own.
fn earliest_reconcile_deadline(
    subscribe_failures: &HashMap<TrackedAgentEventStream, SubscribeBackoff>,
    tracked: &AttachedStreams,
) -> Option<tokio::time::Instant> {
    earliest_backoff_attempt(subscribe_failures)
        .into_iter()
        .chain(tracked.earliest_drain_deadline())
        .min()
}

/// One member event stream a reconciler has attached.
struct StreamAttachment {
    /// Unique per attached stream; matched against [`ForwardedAgentEvent::Closed`].
    generation: u64,
    /// What the stream's events are attributed to. Shared with the stream's
    /// own mapping so a same-actor rebinding re-keys it in place instead of
    /// opening a second stream to the same actor.
    attribution: Arc<std::sync::Mutex<StreamAttribution>>,
    /// The exact actor incarnation the stream belongs to, when its
    /// subscription named it (the console forwarder's local members).
    actor: Option<meerkat_session::LiveSessionActorWitness>,
    /// Cuts the stream off; it then yields [`ForwardedAgentEvent::Abandoned`]
    /// and closes.
    abort: futures::stream::AbortHandle,
    /// Since when this stream, as a predecessor, holds back its member's
    /// next attachment.
    held_since: Option<tokio::time::Instant>,
}

impl StreamAttachment {
    /// Record that this predecessor stream holds back its member's next
    /// attachment at `now`, and cut it off once it has done so for
    /// [`PREDECESSOR_DRAIN_DEADLINE`].
    fn hold(&mut self, now: tokio::time::Instant) {
        let since = *self.held_since.get_or_insert(now);
        if now >= since + PREDECESSOR_DRAIN_DEADLINE && !self.abort.is_aborted() {
            tracing::warn!(
                identity = %lock_attribution(&self.attribution).key.member_identity,
                deadline = ?PREDECESSOR_DRAIN_DEADLINE,
                "meta agent event forwarder: a revoked predecessor's stream stayed open past \
                 its drain deadline; cutting it off with an explicit gap so the successor attaches"
            );
            self.abort.abort();
        }
    }

    fn drain_deadline(&self) -> Option<tokio::time::Instant> {
        self.held_since
            .filter(|_| !self.abort.is_aborted())
            .map(|since| since + PREDECESSOR_DRAIN_DEADLINE)
    }
}

struct StreamAttribution {
    key: TrackedAgentEventStream,
    role: ProfileName,
    durable_identity: Option<Arc<str>>,
    /// The incarnation of the mob the stream was attached to. It stays
    /// when a rebinding re-keys the stream: the stream is still that
    /// mob's.
    mob_incarnation: Option<meerkat_core::service::MobIncarnationId>,
}

impl StreamAttribution {
    fn new(key: TrackedAgentEventStream, role: ProfileName) -> Self {
        let durable_identity = key.durable_identity.as_deref().map(Arc::<str>::from);
        Self {
            key,
            role,
            durable_identity,
            mob_incarnation: None,
        }
    }
}

fn lock_attribution(
    attribution: &std::sync::Mutex<StreamAttribution>,
) -> std::sync::MutexGuard<'_, StreamAttribution> {
    attribution
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Push `stream` into the reconciler's stream set under `key`, attributed
/// through a shared cell, and return its tracking record.
fn attach_member_event_stream(
    streams: &mut SelectAll<TaggedAgentEventStream>,
    key: TrackedAgentEventStream,
    role: ProfileName,
    stream: EventStream,
    actor: Option<meerkat_session::LiveSessionActorWitness>,
    epoch: Option<meerkat_core::comms::SessionEventEpoch>,
    forwarded: Option<Arc<std::sync::Mutex<ForwardedEventIds>>>,
) -> StreamAttachment {
    static NEXT_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let generation = NEXT_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let attribution = Arc::new(std::sync::Mutex::new(StreamAttribution::new(key, role)));
    let events = Arc::clone(&attribution);
    let closing = Arc::clone(&attribution);
    let stream = match forwarded {
        Some(forwarded) => stream
            .filter(move |envelope| {
                let first = forwarded
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .first_sighting(envelope.event_id);
                futures::future::ready(first)
            })
            .boxed(),
        None => stream,
    };
    let (stream, abort) = futures::stream::abortable(stream);
    let cut_off = abort.clone();
    let session_id = actor.as_ref().map(|actor| actor.session_id().clone());
    // Track the first text per attachment, before different members'
    // streams merge. Subsequent deltas keep the ordinary batching cadence.
    let mut awaiting_text = true;
    let mapped = stream
        .map(move |envelope| {
            let first_text = match &envelope.payload {
                AgentEvent::RunStarted { .. } | AgentEvent::TurnStarted { .. } => {
                    awaiting_text = true;
                    false
                }
                AgentEvent::TextDelta { delta, .. } if !delta.is_empty() => {
                    std::mem::take(&mut awaiting_text)
                }
                _ => false,
            };
            let attribution = lock_attribution(&events);
            ForwardedAgentEvent::Event(
                Box::new((
                    attribution.key.runtime_id.clone(),
                    attribution.key.fence_token,
                    attribution.role.clone(),
                    envelope,
                    attribution.durable_identity.clone(),
                    epoch,
                )),
                StreamEventContext {
                    first_text,
                    mob_id: attribution.key.mob_id.clone(),
                    incarnation: attribution.mob_incarnation,
                },
            )
        })
        .chain(
            futures::stream::once(async move {
                let (key, mob_incarnation) = {
                    let attribution = lock_attribution(&closing);
                    (attribution.key.clone(), attribution.mob_incarnation)
                };
                let abandoned = match session_id {
                    Some(session_id) if cut_off.is_aborted() => {
                        Some(ForwardedAgentEvent::Abandoned {
                            key: key.clone(),
                            session_id,
                            generation,
                            mob_incarnation,
                        })
                    }
                    _ => None,
                };
                futures::stream::iter(
                    abandoned
                        .into_iter()
                        .chain([ForwardedAgentEvent::Closed(key, generation)]),
                )
            })
            .flatten(),
        )
        .boxed();
    streams.push(mapped);
    StreamAttachment {
        generation,
        attribution,
        actor,
        abort,
        held_since: None,
    }
}

/// Per-member subscribe-failure backoff for agent-event subscriptions.
/// The forwarder and independent identity-health monitor reconcile on
/// machine-state/mob-set change signals (plus a slow safety tick); without
/// backoff a member that keeps failing `subscribe_agent_events` is retried
/// on every wake indefinitely and floods the log (observed: ~49k "failed to
/// subscribe" warnings over 3.4h on a single wedged-retiring alias). Both
/// retry transient failures with exponential backoff; only the independent
/// health monitor reports persistent loss, once, at the threshold. A failure while
/// the member's mob is stopping or stopped is its teardown, not a transient
/// failure: it parks the member instead ([`mob_is_stopping_or_stopped`]).
struct SubscribeBackoff {
    /// When the next subscribe may be attempted. `None` parks the member
    /// while its mob is stopping or stopped: no deadline ends that, only the
    /// mob running again, so no retry is scheduled for it.
    next_attempt: Option<tokio::time::Instant>,
    consecutive_failures: u32,
}

/// First retry waits one backoff quantum; subsequent retries double up to a
/// cap so a persistently-unsubscribable member costs at most ~1 attempt per
/// `SUBSCRIBE_BACKOFF_MAX`.
const SUBSCRIBE_BACKOFF_BASE: Duration = Duration::from_millis(250);
const SUBSCRIBE_BACKOFF_MAX: Duration = Duration::from_secs(30);
const PERMANENT_STREAM_FAILURE_THRESHOLD: u32 = 4;

/// Upper bound between reconcile passes when no change signal fires. The
/// reconcilers are event-driven (machine-state watches + managed-mob-set
/// epoch + stream closures + backoff deadlines, plus identity binding changes
/// for the health monitor); this tick only bounds drift
/// from signals they cannot observe - a binding change that reaches the
/// identity runtime without a machine transition. (A pass that starts a
/// brand-new mob's watcher is followed by another at once, which covers the
/// changes that landed before the watcher was bound; see
/// [`ReconcileCadence::rebind`].) It must
/// stay slow: the historical 250ms tick made every pass's full member
/// projection an idle-CPU driver on restore-scale mobs.
const RECONCILE_SAFETY_INTERVAL: Duration = Duration::from_secs(30);

/// Wakes the stream reconcilers when membership/binding truth may have moved,
/// replacing the historical 250ms polling tick.
///
/// Wake sources, in no priority order:
/// - any tracked mob's [`meerkat_mob::MobMachineStateChanges`] firing (the
///   mob actor publishes on every applied machine input),
/// - the managed mob-set epoch changing (child mob created/removed),
/// - Core's binding of an identity changing (identity health monitor only),
/// - the earliest pending subscribe-backoff deadline,
/// - the [`RECONCILE_SAFETY_INTERVAL`] safety tick.
///
/// Watchers are keyed by mob id and RETAINED across rebinds so their
/// internally-tracked seen-version survives: a state change landing while a
/// reconcile pass runs still wakes the next wait. Only a mob first seen by
/// the previous pass starts a fresh watcher, and that pass is followed by
/// another at once, which covers the changes that landed before the watcher
/// was bound (a member that went live while the first pass ran). Closed
/// watchers (actor gone) are dropped on rebind and on wake so a destroyed mob
/// cannot busy-wake the loop.
struct ReconcileCadence {
    machine_watchers: BTreeMap<String, meerkat_mob::MobMachineStateChanges>,
    mob_set_changes: Option<tokio::sync::watch::Receiver<u64>>,
    /// Identity binding changes (identity health monitor only): the monitor
    /// attaches a member only once the identity runtime has registered it,
    /// and a registration can land with no mob machine transition after it.
    binding_changes: Option<tokio::sync::watch::Receiver<u64>>,
    /// Absolute deadline for the next safety reconcile, anchored at the last
    /// completed reconcile pass ([`Self::rebind`]). Persisting it here is
    /// load-bearing: the callers' outer `select!` drops and recreates the
    /// [`Self::wait`] future on every forwarded member event, so a deadline
    /// computed inside `wait` would reset under sustained event traffic and
    /// the safety reconcile would never fire.
    next_safety_deadline: tokio::time::Instant,
}

impl ReconcileCadence {
    fn new(agent_mob_mcp_state: &Option<Arc<meerkat_mob_mcp::MobMcpState>>) -> Self {
        Self {
            machine_watchers: BTreeMap::new(),
            mob_set_changes: agent_mob_mcp_state
                .as_ref()
                .map(|state| state.mob_set_changes()),
            binding_changes: None,
            next_safety_deadline: tokio::time::Instant::now() + RECONCILE_SAFETY_INTERVAL,
        }
    }

    /// Also wake on identity binding changes.
    fn with_binding_changes(mut self, binding_changes: tokio::sync::watch::Receiver<u64>) -> Self {
        self.binding_changes = Some(binding_changes);
        self
    }

    /// Rebind the watcher set to the exact handles the reconcile pass just
    /// enumerated, keeping existing watchers (and their seen-versions) alive.
    /// Every reconcile pass ends here, so this is also where the safety
    /// deadline is re-armed: drift from watch-invisible signals is bounded
    /// relative to the last reconcile, not the last wake attempt.
    ///
    /// A watcher started here sees only the changes after it: a member of a
    /// mob this pass saw first that went live while the pass ran (a boot
    /// wake, a run resumed at boot) changed nothing it will see. So a pass
    /// that started a watcher is followed by another pass at once, which
    /// reads every member again with the watcher in place.
    fn rebind(&mut self, handles: &[MobHandle]) {
        let mut next = BTreeMap::new();
        let mut started = false;
        for handle in handles {
            let key = handle.mob_id().to_string();
            let watcher = match self.machine_watchers.remove(&key) {
                Some(watcher) => watcher,
                None => {
                    // A closed watcher (the mob's actor is gone) starts
                    // nothing: it would only busy-wake the loop.
                    let watcher = handle.machine_state_changes();
                    started |= !watcher.is_closed();
                    watcher
                }
            };
            if !watcher.is_closed() {
                next.insert(key, watcher);
            }
        }
        self.machine_watchers = next;
        let now = tokio::time::Instant::now();
        self.next_safety_deadline = if started {
            now
        } else {
            now + RECONCILE_SAFETY_INTERVAL
        };
    }

    /// Wait for the next reconcile trigger. `next_backoff_attempt` is the
    /// earliest pending subscribe retry, if any.
    async fn wait(&mut self, next_backoff_attempt: Option<tokio::time::Instant>) {
        let now = tokio::time::Instant::now();
        let mut deadline = self.next_safety_deadline;
        if let Some(attempt) = next_backoff_attempt {
            deadline = deadline.min(attempt.max(now));
        }

        let Self {
            machine_watchers,
            mob_set_changes,
            binding_changes,
            ..
        } = self;

        // Await "any machine watcher fired". A closed watcher is removed
        // in-place so it cannot immediately re-wake the caller.
        let machine_change = async {
            if machine_watchers.is_empty() {
                std::future::pending::<()>().await;
                return;
            }
            let keys: Vec<String> = machine_watchers.keys().cloned().collect();
            let closed_key = {
                let futures: Vec<_> = machine_watchers
                    .values_mut()
                    .map(|watcher| Box::pin(watcher.changed()))
                    .collect();
                let (result, index, rest) = futures::future::select_all(futures).await;
                drop(rest);
                result.is_err().then(|| keys[index].clone())
            };
            if let Some(key) = closed_key {
                machine_watchers.remove(&key);
            }
        };

        let mob_set_change = async {
            match mob_set_changes.as_mut() {
                Some(rx) => rx.changed().await,
                None => std::future::pending().await,
            }
        };

        let binding_change = async {
            match binding_changes.as_mut() {
                Some(rx) => rx.changed().await,
                None => std::future::pending().await,
            }
        };

        let (mob_set_closed, binding_closed) = tokio::select! {
            () = machine_change => (false, false),
            result = mob_set_change => (result.is_err(), false),
            result = binding_change => (false, result.is_err()),
            () = tokio::time::sleep_until(deadline) => (false, false),
        };
        if binding_closed {
            self.binding_changes = None;
        }
        if mob_set_closed {
            // The dispatcher state is gone; a closed watch completes
            // immediately, so it must not stay selectable.
            self.mob_set_changes = None;
        }
    }
}

/// Earliest pending subscribe-backoff deadline, if any member is waiting.
fn earliest_backoff_attempt(
    subscribe_failures: &HashMap<TrackedAgentEventStream, SubscribeBackoff>,
) -> Option<tokio::time::Instant> {
    subscribe_failures
        .values()
        .filter_map(|backoff| backoff.next_attempt)
        .min()
}

fn subscribe_backoff_delay(consecutive_failures: u32) -> Duration {
    SUBSCRIBE_BACKOFF_BASE
        .saturating_mul(1u32 << consecutive_failures.min(7))
        .min(SUBSCRIBE_BACKOFF_MAX)
}

/// Whether the console forwarder should hold a live agent-event subscription
/// for a member in this lifecycle state. Only `Active` members have a live
/// runtime delta stream; subscribing a `Retiring`/`Broken`/`Completed` member
/// (which can still carry stale binding atoms) fails every reconcile tick.
fn forwarder_should_subscribe(status: MobMemberStatus) -> bool {
    matches!(status, MobMemberStatus::Active)
}

/// Whether `handle`'s mob is stopping or stopped, so a member subscribe that
/// failed is the mob tearing its members down rather than a spawn or resume
/// race: the mob's admission is closed (it never reopens), or its last
/// published phase is Stopped, Completed or Destroyed. Each teardown Meta
/// drives says so before the members' sessions end: its shutdown stops the
/// mob before the terminal teardown (Meerkat's own `MobHandle::shutdown`
/// publishes Stopped only at its end), its child stand-down closes each
/// child's admission first, and a destroy publishes Destroyed when its
/// durable destroy marker is written, before the members are disposed. A
/// destroy also marks every member Retiring, and the forwarder subscribes
/// only Active members ([`forwarder_should_subscribe`]). What the actor
/// answered does not count: an actor that refuses with a closed channel
/// while its mob runs and admits died, and its members keep the warning,
/// the backoff and the failure count.
fn mob_is_stopping_or_stopped(handle: &MobHandle) -> bool {
    handle.admission_closed().borrow().is_some()
        || matches!(
            handle.status_observation_snapshot(),
            MobState::Stopped | MobState::Completed | MobState::Destroyed
        )
}

/// Whether a member of `mob_id` whose identity is `durable_identity` is a
/// member of the identity runtime `identity_plane` holds. A plane answers
/// for its own mob only: a member of any other mob is not one of its
/// members, whatever identity it resolves to.
async fn identity_member_registered(
    mob_id: &str,
    durable_identity: Option<&str>,
    identity_plane: Option<&crate::mob_handle_runtime::MobIdentityPlane>,
) -> bool {
    let (Some(durable_identity), Some(identity_plane)) = (durable_identity, identity_plane) else {
        return false;
    };
    let (Some(authority), Ok(identity)) = (
        identity_plane.attached_for(mob_id),
        crate::identity_first::AgentIdentity::parse(durable_identity),
    ) else {
        return false;
    };
    authority.contains(&identity).await
}

/// The per-session envelope sequence through which run terminals were
/// credited to the identity completion cursor.
///
/// Meerkat numbers a session's events monotonically within one sequence
/// space (a session service for a local member, an event pump residency for
/// a placed one; [`meerkat_core::comms::SessionEventEpoch`]) and replays
/// retained events from a cursor. The identity health monitor's replaying
/// streams and the completion-cursor drain ([`ReplayedCompletionDrain`]) both
/// read those events; each claims an envelope's sequence before crediting it,
/// and a claim succeeds only above the session's high-water in the same
/// space, so every envelope is credited by exactly one of them. Both read in
/// sequence order, so an envelope skipped by one was already claimed by the
/// other. A terminal is claimed and credited under the identity's
/// completion-credit lock ([`crate::identity_first::IdentityRuntime::credit_observed_terminal`]),
/// which a cursor read holds across its drain, so a read never sees a claim
/// without its credit. A new sequence space (a placed member's host restart)
/// restarts the session's high-water.
#[derive(Default)]
struct HealthCompletionLedger {
    sessions: std::sync::Mutex<HashMap<meerkat_core::types::SessionId, SessionCreditLedger>>,
}

/// One session's credited positions, per sequence space. A space's
/// high-water is kept even after a newer space appears, so a late stream of
/// an older space (a replaced placed residency) re-attaching claims nothing
/// it already credited.
#[derive(Default)]
struct SessionCreditLedger {
    /// The newest space observed; the drain resumes in it.
    current: ResumeSpace,
    high_water: HashMap<Option<meerkat_core::comms::SessionEventEpoch>, u64>,
}

/// The sequence space a session's drain resumes in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum ResumeSpace {
    /// Nothing claimed yet: read from the earliest retained event.
    #[default]
    Unclaimed,
    /// The newest space claimed in is unnamed (a live-only source): no
    /// cursor can resume in it.
    Unnamed,
    /// Resume after this space's high-water.
    Named(meerkat_core::comms::SessionEventEpoch),
}

impl HealthCompletionLedger {
    fn lock(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<meerkat_core::types::SessionId, SessionCreditLedger>>
    {
        self.sessions
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Claim `seq` of `session_id` in sequence space `epoch` for crediting.
    /// `false` when an envelope at or past it was already claimed in that
    /// space. Synthetic gap markers carry sequence 0 and are never claimed.
    fn claim(
        &self,
        session_id: &meerkat_core::types::SessionId,
        epoch: Option<meerkat_core::comms::SessionEventEpoch>,
        seq: u64,
    ) -> bool {
        if seq == 0 {
            return false;
        }
        let mut sessions = self.lock();
        let session = sessions.entry(session_id.clone()).or_default();
        if !session.high_water.contains_key(&epoch) {
            // A space not seen before is the newest one.
            session.current = match epoch {
                Some(epoch) => ResumeSpace::Named(epoch),
                None => ResumeSpace::Unnamed,
            };
        }
        let high_water = session.high_water.entry(epoch).or_default();
        if seq <= *high_water {
            return false;
        }
        *high_water = seq;
        true
    }

    /// Where the drain resumes reading `session_id`'s events: after the
    /// newest space's high-water, or from the earliest retained event.
    fn resume_cursor(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> meerkat_core::comms::SessionEventCursor {
        let sessions = self.lock();
        let Some(session) = sessions.get(session_id) else {
            return meerkat_core::comms::SessionEventCursor::Earliest;
        };
        match session.current {
            ResumeSpace::Named(epoch) => meerkat_core::comms::SessionEventCursor::After {
                epoch,
                seq: session.high_water.get(&Some(epoch)).copied().unwrap_or(0),
            },
            _ => meerkat_core::comms::SessionEventCursor::Earliest,
        }
    }
}

/// Credits the run terminals a member's actor already published but the
/// identity health monitor has not credited yet, before every completion
/// cursor read ([`crate::identity_first::runtime::PendingCompletionDrain`]).
///
/// It replays the session's retained events after the ledger's high-water.
/// Meerkat captures the replayed prefix atomically with publication, so
/// every terminal published before the read is in it; only that prefix is
/// consumed (the subscription's live tail is left to the monitor). The
/// caller holds the identity's completion-credit lock throughout.
struct ReplayedCompletionDrain {
    session_service: Arc<dyn meerkat_mob::MobSessionService>,
    ledger: Arc<HealthCompletionLedger>,
}

#[async_trait::async_trait]
impl crate::identity_first::runtime::PendingCompletionDrain for ReplayedCompletionDrain {
    async fn drain(
        &self,
        session_id: &meerkat_core::types::SessionId,
    ) -> crate::identity_first::runtime::PendingRunTerminals {
        use futures::FutureExt as _;
        use meerkat_core::comms::{SessionEventCursorRejection, StreamError};
        let mut terminals = crate::identity_first::runtime::PendingRunTerminals::default();
        let mut cursor = self.ledger.resume_cursor(session_id);
        let subscription = loop {
            match self
                .session_service
                .subscribe_agent_session_events_from(session_id, cursor)
                .await
            {
                Ok(subscription) => break subscription,
                // A new sequence space: read it from its earliest retained
                // event. Its envelopes are claimed in their own space's
                // high-water, so nothing it holds was credited before.
                Err(StreamError::CursorRejected {
                    reason: SessionEventCursorRejection::EpochMismatch { .. },
                    ..
                }) if cursor != meerkat_core::comms::SessionEventCursor::Earliest => {
                    cursor = meerkat_core::comms::SessionEventCursor::Earliest;
                }
                // No live actor serves the session here (a placed member, or
                // one not materialized yet): nothing is retained to credit.
                Err(_) => return terminals,
            }
        };
        let epoch = subscription.epoch;
        let mut stream = subscription.stream;
        while let Some(Some(envelope)) = stream.next().now_or_never() {
            // Claim every envelope so the high-water tracks the read
            // position; only a claimed terminal is credited.
            let claimed = self.ledger.claim(session_id, epoch, envelope.seq);
            match envelope.payload {
                AgentEvent::RunCompleted { .. } if claimed => terminals.completed += 1,
                AgentEvent::RunFailed { .. } if claimed => terminals.failed += 1,
                _ => {}
            }
        }
        terminals
    }
}

/// Advance an identity's completion cursor when meerkat reports that one of
/// its turns finished.
///
/// This is the only place the cursor moves in production, and it is driven by
/// the run-completion EVENT rather than by polling a projection on purpose: a
/// poll cannot distinguish "new turn, byte-identical output" from "no new
/// turn", which is exactly the defect the cursor closes. The identity health
/// monitor is the right host because it drains its own subscription set — a
/// full console channel cannot starve it.
///
/// Losing the subscription mid-turn means a missed completion, so the cursor
/// under-counts rather than over-counts: a waiter times out instead of being
/// told a turn finished that did not. A completion that happened before a
/// cursor read is never credited after it: every cursor read first credits
/// the completions the actor already published
/// ([`ReplayedCompletionDrain`]), and the [`HealthCompletionLedger`] lets
/// each envelope be credited once, by the drain or by the monitor's
/// replaying stream, claimed and credited under the identity's
/// completion-credit lock. Returns whether this envelope credited a
/// completion.
async fn record_identity_turn_completion(
    identity_runtime: &Arc<std::sync::RwLock<Option<Arc<crate::identity_first::IdentityRuntime>>>>,
    ledger: &HealthCompletionLedger,
    durable_identity: Option<&str>,
    epoch: Option<meerkat_core::comms::SessionEventEpoch>,
    envelope: &meerkat_core::event::EventEnvelope<AgentEvent>,
) -> bool {
    let claim = || {
        envelope
            .source_session_id()
            .is_some_and(|session_id| ledger.claim(session_id, epoch, envelope.seq))
    };
    let failed = match envelope.payload {
        AgentEvent::RunCompleted { .. } => false,
        AgentEvent::RunFailed { .. } => true,
        // Claim every envelope, not only terminals, so the ledger's
        // high-water tracks the stream's position.
        _ => {
            claim();
            return false;
        }
    };
    let authority = identity_runtime
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    let identity = durable_identity.and_then(|label| {
        crate::identity_first::AgentIdentity::parse(label)
            .inspect_err(|error| {
                tracing::debug!(
                    identity = %label,
                    error = %error,
                    "meta identity health monitor: run completion carried an unparseable durable identity"
                );
            })
            .ok()
    });
    let (Some(authority), Some(identity)) = (authority, identity) else {
        claim();
        return false;
    };
    authority
        .credit_observed_terminal(&identity, failed, claim)
        .await
}

fn note_identity_stream_closed(
    tracked_key: &TrackedAgentEventStream,
    identity_plane: &crate::mob_handle_runtime::MobIdentityPlane,
    detail: &str,
) {
    let Some(durable_identity) = tracked_key.durable_identity.as_deref() else {
        return;
    };
    // The stream of another mob's member is not this plane's to note.
    let Some(authority) = identity_plane.attached_for(&tracked_key.mob_id) else {
        return;
    };
    let identity = match crate::identity_first::AgentIdentity::parse(durable_identity) {
        Ok(identity) => identity,
        Err(error) => {
            tracing::warn!(
                identity = %durable_identity,
                error = %error,
                "meta agent event forwarder: roster identity cannot be mapped to identity authority"
            );
            return;
        }
    };
    // A closed stream is a fact about Meta's subscription, not about the
    // member: Core owns the member's liveness and restore, so nothing
    // is marked broken or repaired here. The note wakes the views and the
    // completion waiters; the reconcile loop re-attaches the stream.
    authority.note_member_stream_closed(&identity, detail);
}

/// What a pass reads of one mob it follows before it asks the mob set
/// anything: the mob, what the host's table said of it (whether a request
/// can name it; `None`: the table could not say), and the mob of the
/// member that created it, read from the handle the pass holds (`Ok(None)`:
/// no member created it; an error: its creation record could not be read).
struct ReadOfAHandle {
    mob_id: MobId,
    a_request_can_name_it: Option<bool>,
    creating_mob: Result<Option<MobId>, ()>,
}

/// How many levels of the followed mobs' lines one pass asks the set to
/// read: no line of mobs is longer.
const LONGEST_LINE_A_PASS_READS: usize = 16;

/// The event selection of each mob whose member streams the forwarder
/// follows, read at each of its passes over the mob set.
///
/// A host whose table serves no other mob, and served none while this
/// forwarder ran, keeps nothing here and reads nothing of any mob: every
/// event is of the launch selection. Once another mob is served, each pass
/// reads every mob it followed anew ([`EventSelection::of_a_pass`]), so a
/// mob created under an id an earlier mob had is read as itself. Of the
/// mobs a pass no longer follows it keeps those that are not of the launch
/// selection, for the forwarder's life (an event that arrives after its
/// mob left the set, from a stream that closes behind a destroy or an
/// unload, is still that mob's), and those a followed mob names as its
/// creating mob. A pass that runs once the runtime's shutdown has begun
/// reads nothing: the table answers no request then, the selections stand
/// as the last pass read them, and a mob first followed then is of no
/// selection on a host that ever held another mob. A shutdown that begins
/// while a pass is under way is the same to that pass: it writes nothing
/// before its end, looks at the table's close again there, and if the
/// close began it drops what it read.
///
/// One rule holds through all of it: what a pass cannot read is of no
/// selection, never the launch's. The shortcut "every event is the launch
/// selection" is taken only when the table says that the host lists no
/// other mob; while that is not known (the set's inventory could not be
/// read, or it knows a mob it has not loaded and has not read) the pass
/// reads. A mob the table could not confirm is not "a mob no request can
/// name", and a mob no pass read is not the launch's while the passes
/// read.
///
/// After a restart the set has read none of its stored mobs yet. A pass
/// asks it for the record of each creating mob a followed mob's line
/// needs ([`FollowedMob::unread_on_the_lines`]): one open of that mob's
/// store, no load and no actor, and the set's record keeps the answer.
/// It asks up the line and no further: at most one open for each mob on
/// the lines of the mobs it follows that the set has not read, each mob
/// once. A record that cannot be read keeps the mobs below it of no
/// selection; it is logged once and not asked again.
struct EventSelections {
    /// The runtime's table of the mobs it serves beside the launch mob.
    hosted_mobs: std::sync::Weak<mob_entries::MobEntries>,
    by_mob: HashMap<String, EventSelection>,
    /// The forwarder's own mob, as the passes named it: its events are the
    /// launch selection always, and no pass keeps it among the mobs it
    /// read.
    launch: Option<String>,
    /// Whether the last pass that decided read the mobs it followed. While
    /// it did, a mob no pass read is of no selection; while the last pass
    /// knew that the host lists no other mob and keeps nothing of one,
    /// every event is the launch selection, as on a host of one mob.
    reads: bool,
    /// Whether a pass has decided yet (it found nothing to read, or it
    /// read). Until one has, these selections know nothing of the host,
    /// and what the table knows of the host's other mobs starts anew at a
    /// start: on a closing table every mob they meet is of no selection,
    /// whatever the table says. The cost: on a host of one mob whose
    /// shutdown begins before the first decided pass, the events that the
    /// mobs its members created emit in that shutdown are of no selection.
    decided: bool,
    /// The mobs the last pass that decided followed: on a closing table
    /// they keep what that pass knew, and any other mob is met for the
    /// first time.
    followed_at_the_last_pass: HashSet<String>,
    /// The mobs that have a member stream attached now, as the forwarder
    /// said before the pass ([`Self::note_streams`]): what is kept of such
    /// a mob is not dropped while an event of it can still come.
    with_a_stream: HashSet<String>,
    /// The mobs that are not loaded whose creation record the set could
    /// not read when a pass asked for it: said once in the log, and not
    /// asked again.
    not_readable: BTreeSet<MobId>,
    /// Who created each mob the last pass followed, read from its creation
    /// record once for each incarnation of the mob: the record never
    /// changes while the mob lives, and a mob created under the id again
    /// is another incarnation.
    creators: HashMap<String, (meerkat_core::service::MobIncarnationId, Option<MobId>)>,
    /// Test seam: what the next pass runs once, after it found the table
    /// not closing and before it asks the table anything.
    #[cfg(test)]
    after_the_first_look: Option<Box<dyn FnOnce() + Send>>,
}

impl EventSelections {
    fn new(hosted_mobs: std::sync::Weak<mob_entries::MobEntries>) -> Self {
        Self {
            hosted_mobs,
            by_mob: HashMap::new(),
            launch: None,
            reads: false,
            decided: false,
            followed_at_the_last_pass: HashSet::new(),
            with_a_stream: HashSet::new(),
            not_readable: BTreeSet::new(),
            creators: HashMap::new(),
            #[cfg(test)]
            after_the_first_look: None,
        }
    }

    /// The mobs that have a member stream attached now. The forwarder says
    /// it before each pass; a pass keeps what it knows of such a mob after
    /// the mob left the set, so that an event that is still on its way is
    /// filed as the events before it.
    fn note_streams(&mut self, with_a_stream: HashSet<String>) {
        self.with_a_stream = with_a_stream;
    }

    /// Read the selection of each mob of a pass: `launch` is the forwarder's
    /// own mob, `handles` the mobs the pass followed and `set` the mob set
    /// they are of. Nothing is loaded: the table is asked which of the
    /// loaded mobs it serves, a creation record is read from a handle the
    /// pass holds, and the set is asked for what its records keep of the
    /// mobs that are not loaded, so that a creating mob that is merely not
    /// loaded does not cut the line from a mob to the mob above it. The
    /// one store a pass has opened is that of a mob on a followed mob's
    /// line whose creation the set has not read, asked for by name.
    async fn read(
        &mut self,
        launch: &MobHandle,
        handles: &[MobHandle],
        set: Option<&meerkat_mob_mcp::MobMcpState>,
    ) {
        let Some(hosted_mobs) = self.hosted_mobs.upgrade() else {
            return;
        };
        self.launch
            .get_or_insert_with(|| launch.mob_id().to_string());
        // A table that is closing answers no request, and a pass that read
        // it would take every mob of the host for a mob no request can
        // name: what the last pass read stands, to the last event of a
        // shutdown.
        if hosted_mobs.is_closing() {
            self.stand_on_a_closing_table(&hosted_mobs, launch.mob_id(), handles);
            return;
        }
        #[cfg(test)]
        if let Some(begin) = self.after_the_first_look.take() {
            begin();
        }
        // One question first: a host that serves no other mob, and holds
        // nothing of one it served, reads no creation record at all. The
        // table must SAY that it lists no other mob: while that is not
        // known the pass reads.
        if EventSelection::a_pass_reads_nothing(
            EventSelection::another_mob_is_listed(hosted_mobs.lists_another_mob().await),
            &self.by_mob,
        ) {
            // The shutdown may have begun since the pass looked: "no other
            // mob is listed" is then a closing table's answer, and nothing
            // is cleared on it.
            if hosted_mobs.is_closing() {
                self.stand_on_a_closing_table(&hosted_mobs, launch.mob_id(), handles);
                return;
            }
            self.followed_at_the_last_pass = handles
                .iter()
                .map(|handle| handle.mob_id().to_string())
                .collect();
            self.by_mob.clear();
            self.creators.clear();
            self.reads = false;
            self.decided = true;
            return;
        }
        // What the set's records keep of the mobs it has not loaded. No
        // store is opened for this reading.
        let mut records = match set {
            Some(set) => set.mob_inventory().await.ok(),
            None => None,
        };
        // Each followed mob with what the table says of it (`None`: it
        // could not say) and the mob of the member that created it, read
        // from the handle the pass holds.
        let mut of_the_handles: Vec<ReadOfAHandle> = Vec::with_capacity(handles.len());
        for handle in handles {
            let mob_id = handle.mob_id();
            if mob_id == launch.mob_id() {
                continue;
            }
            let a_request_can_name_it = hosted_mobs.serves_read(mob_id).await;
            let creating_mob = if a_request_can_name_it == Some(true) {
                Ok(None)
            } else {
                self.creating_mob_of(handle).await
            };
            of_the_handles.push(ReadOfAHandle {
                mob_id: mob_id.clone(),
                a_request_can_name_it,
                creating_mob,
            });
        }
        // A creating mob a followed mob's line needs and the set has not
        // read is asked for, by name: that one store is opened once, and
        // the set's record keeps what it says. One level of every line at
        // a time, and never past a line's length. This is the only place a
        // pass has a store opened.
        if let (Some(set), Some(inventory)) = (set, records.as_mut()) {
            let lines: Vec<FollowedMob> = of_the_handles
                .iter()
                .map(|read| FollowedMob {
                    mob_id: read.mob_id.clone(),
                    served: false,
                    created_by: match &read.creating_mob {
                        Ok(Some(creating_mob)) => CreatedBy::MemberOf {
                            mob_id: creating_mob.clone(),
                            served: false,
                        },
                        Ok(None) => CreatedBy::NoMember,
                        Err(()) => CreatedBy::Unread,
                    },
                })
                .collect();
            // Each mob is asked once in a pass.
            let mut asked: BTreeSet<MobId> = BTreeSet::new();
            for _ in 0..LONGEST_LINE_A_PASS_READS {
                let to_ask: Vec<MobId> = FollowedMob::unread_on_the_lines(
                    launch.mob_id(),
                    &lines,
                    &inventory.dormant,
                    &inventory.dormant_creation,
                )
                .into_iter()
                .filter(|mob_id| !self.not_readable.contains(mob_id) && !asked.contains(mob_id))
                .collect();
                if to_ask.is_empty() {
                    break;
                }
                for mob_id in to_ask {
                    match set.unloaded_mob_creation(&mob_id).await {
                        Ok(Some(_)) => {}
                        // The set's answer: the record cannot be read.
                        Ok(None) => {
                            tracing::warn!(
                                mob_id = %mob_id,
                                "meta agent event forwarder: the creation record of a mob that \
                                 is not loaded cannot be read; the events of the mobs below it \
                                 are of no selection"
                            );
                            self.not_readable.insert(mob_id.clone());
                        }
                        // The set did not take the question: the next pass
                        // asks again, and until then the mobs below are of
                        // no selection.
                        Err(error) => {
                            tracing::warn!(
                                mob_id = %mob_id,
                                %error,
                                "meta agent event forwarder: the creation record of a mob that \
                                 is not loaded was not read; the next pass asks again"
                            );
                        }
                    }
                    asked.insert(mob_id);
                }
                let Ok(read_again) = set.mob_inventory().await else {
                    break;
                };
                *inventory = read_again;
            }
        }
        let the_table_answers = hosted_mobs.answers_requests();
        let mut followed: Vec<FollowedMob> = Vec::with_capacity(of_the_handles.len());
        for ReadOfAHandle {
            mob_id,
            a_request_can_name_it,
            creating_mob,
        } in of_the_handles
        {
            let served = a_request_can_name_it == Some(true);
            let created_by = match creating_mob {
                _ if served => CreatedBy::NoMember,
                Ok(Some(creating_mob)) => {
                    let a_request_can_name_it = Self::a_request_can_name(
                        &hosted_mobs,
                        records.as_ref(),
                        launch.mob_id(),
                        &creating_mob,
                        the_table_answers,
                    )
                    .await;
                    CreatedBy::by_a_member_of(creating_mob, a_request_can_name_it)
                }
                Ok(None) => CreatedBy::by_no_member(a_request_can_name_it),
                Err(()) => CreatedBy::Unread,
            };
            followed.push(FollowedMob {
                mob_id,
                served,
                created_by,
            });
        }
        // The mobs the set knows and has not loaded, as its records keep
        // their creation: none is loaded and no store is opened for them.
        if let Some(inventory) = records.as_ref() {
            let not_loaded = FollowedMob::not_loaded(
                launch.mob_id(),
                &followed,
                &inventory.dormant,
                &inventory.dormant_creation,
            );
            for (mob_id, creating_mob) in not_loaded {
                let a_request_can_name_it = EventSelection::named_by_the_records(
                    inventory.dormant_creation.get(&mob_id),
                    the_table_answers,
                );
                let served = a_request_can_name_it == Some(true);
                let created_by = match creating_mob {
                    _ if served => CreatedBy::NoMember,
                    Ok(Some(creating_mob)) => {
                        let a_request_can_name_it = Self::a_request_can_name(
                            &hosted_mobs,
                            Some(inventory),
                            launch.mob_id(),
                            &creating_mob,
                            the_table_answers,
                        )
                        .await;
                        CreatedBy::by_a_member_of(creating_mob, a_request_can_name_it)
                    }
                    Ok(None) => CreatedBy::by_no_member(a_request_can_name_it),
                    Err(()) => CreatedBy::Unread,
                };
                followed.push(FollowedMob {
                    mob_id,
                    served,
                    created_by,
                });
            }
        }
        // The shutdown may have begun while the pass read: every answer of
        // the table since then is a closing table's. The flag goes one
        // way, so one look here, with no wait between it and the writes,
        // says whether any answer was one: if so the pass drops what it
        // read and stands as one that began after the shutdown did.
        if hosted_mobs.is_closing() {
            self.stand_on_a_closing_table(&hosted_mobs, launch.mob_id(), handles);
            return;
        }
        self.reads = true;
        self.decided = true;
        self.followed_at_the_last_pass = handles
            .iter()
            .map(|handle| handle.mob_id().to_string())
            .collect();
        let read = EventSelection::of_a_pass(launch.mob_id(), &followed, &self.by_mob);
        let named_as_creating_mob: HashSet<&str> = followed
            .iter()
            .filter_map(|mob| match &mob.created_by {
                CreatedBy::MemberOf { mob_id, .. } => Some(mob_id.as_str()),
                CreatedBy::NoMember | CreatedBy::Unread => None,
            })
            .collect();
        // A launch selection is kept while its mob still has a stream
        // attached: an event of a mob that left the set can still come,
        // and a mob no pass read is of no selection while the passes read.
        let with_a_stream = &self.with_a_stream;
        self.by_mob.retain(|mob_id, selection| {
            *selection != EventSelection::Launch
                || named_as_creating_mob.contains(mob_id.as_str())
                || with_a_stream.contains(mob_id)
        });
        self.by_mob.extend(read);
        self.creators
            .retain(|mob_id, _| followed.iter().any(|mob| mob.mob_id.as_str() == mob_id));
    }

    /// A pass on a table that is closing: nothing can be read, and what the
    /// last pass that decided read stands. Where no pass has decided yet,
    /// every mob this pass meets is of no selection. Else a mob it meets for
    /// the first time is of no selection on a host that ever held another mob,
    /// whether or not anything is kept of other mobs; what is kept under
    /// its own id (a mob that was not loaded at the last pass) stands. A
    /// mob the last pass followed keeps what that pass knew of it.
    fn stand_on_a_closing_table(
        &mut self,
        hosted_mobs: &mob_entries::MobEntries,
        launch: &MobId,
        handles: &[MobHandle],
    ) {
        let hosted_another_mob = hosted_mobs.hosted_another_mob();
        for handle in handles {
            let mob_id = handle.mob_id();
            if mob_id != launch
                && EventSelection::first_met_on_a_closing_table_is_unselected(
                    self.decided,
                    hosted_another_mob,
                    self.followed_at_the_last_pass.contains(mob_id.as_str()),
                )
            {
                self.by_mob
                    .entry(mob_id.to_string())
                    .or_insert_with(|| EventSelection::Unselected(mob_id.clone()));
            }
        }
    }

    /// Whether a request can name `mob` as a mob of the host other than the
    /// launch mob, asked without opening a store: no for the launch mob;
    /// for a mob the set has not loaded, what its record says
    /// ([`EventSelection::named_by_the_records`]); for any other mob, what
    /// the table says. `None`: not known.
    async fn a_request_can_name(
        hosted_mobs: &mob_entries::MobEntries,
        records: Option<&meerkat_mob_mcp::MobInventory>,
        launch: &MobId,
        mob: &MobId,
        the_table_answers: bool,
    ) -> Option<bool> {
        if mob == launch {
            return Some(false);
        }
        if let Some(records) = records
            && records.dormant.contains(mob)
        {
            return EventSelection::named_by_the_records(
                records.dormant_creation.get(mob),
                the_table_answers,
            );
        }
        hosted_mobs.serves_read(mob).await
    }

    /// The mob of the member that created `handle`'s mob, `None` for a mob
    /// no member created, and an error when its creation record cannot be
    /// read (the next pass reads it again).
    async fn creating_mob_of(&mut self, handle: &MobHandle) -> Result<Option<MobId>, ()> {
        let incarnation = handle.incarnation();
        if let Some((read_of, creating_mob)) = self.creators.get(handle.mob_id().as_str())
            && *read_of == incarnation
        {
            return Ok(creating_mob.clone());
        }
        let creating_mob = match handle.provenance().await {
            Ok(provenance) => CreatedBy::creating_mob(&provenance)?.cloned(),
            Err(_) => return Err(()),
        };
        self.creators.insert(
            handle.mob_id().to_string(),
            (incarnation, creating_mob.clone()),
        );
        Ok(creating_mob)
    }

    /// The selection of an event of the mob `mob_id`: the launch selection
    /// for the forwarder's own mob, what the passes read of any other mob,
    /// and for a mob no pass read what
    /// [`EventSelection::of_a_mob_no_pass_read`] says.
    fn of(&self, mob_id: &str) -> EventSelection {
        if self.launch.as_deref() == Some(mob_id) {
            return EventSelection::Launch;
        }
        self.by_mob
            .get(mob_id)
            .cloned()
            .unwrap_or_else(|| EventSelection::of_a_mob_no_pass_read(self.reads, mob_id))
    }

    /// The forwarded marker of a stream the reconciler cut off
    /// ([`ForwardedAgentEvent::Abandoned`]), filed as the events of its
    /// stream are: with its mob's selection and at the incarnation of the
    /// mob the stream was attached to. `None` for any other forwarded
    /// event.
    fn gap_marker_of(&self, forwarded: ForwardedAgentEvent) -> Option<ForwardedMemberEvent> {
        let ForwardedAgentEvent::Abandoned {
            key,
            session_id,
            generation,
            mob_incarnation,
        } = forwarded
        else {
            return None;
        };
        let mut gap = predecessor_stream_gap_event(&key, &session_id, generation);
        gap.selection = self.of(&key.mob_id);
        gap.mob_incarnation = mob_incarnation;
        Some(gap)
    }
}

async fn run_resilient_mob_agent_event_forwarder(
    handle: MobHandle,
    agent_mob_mcp_state: Option<Arc<meerkat_mob_mcp::MobMcpState>>,
    event_tx: Sender<ForwardedMemberEvent>,
    mob_events: MobEventsStore,
    hosted_mobs: std::sync::Weak<mob_entries::MobEntries>,
    mut host_events: Receiver<HostMemberEvent>,
    first_text_ready: Arc<Notify>,
) {
    let mut streams: SelectAll<TaggedAgentEventStream> = SelectAll::new();
    let mut tracked = AttachedStreams::default();
    let mut subscribe_failures: HashMap<TrackedAgentEventStream, SubscribeBackoff> = HashMap::new();
    let mut cadence = ReconcileCadence::new(&agent_mob_mcp_state);
    // Read after each pass, before the next event is taken: a stream's
    // events are selected as its mob's from its first event on.
    let mut selections = EventSelections::new(hosted_mobs);

    let handles = Box::pin(reconcile_agent_event_streams(
        &handle,
        &agent_mob_mcp_state,
        &mut tracked,
        &mut subscribe_failures,
        &mut streams,
        None,
    ))
    .await;
    selections.note_streams(tracked.mobs_with_a_stream());
    selections
        .read(&handle, &handles, agent_mob_mcp_state.as_deref())
        .await;
    cadence.rebind(&handles);
    // Only the watchers outlive the pass. A child mob handle kept for the
    // forwarder's life would keep that child's database observer alive, and
    // the child's destroy would leave its storage cleanup outstanding.
    drop(handles);

    loop {
        tokio::select! {
            Some(forwarded) = streams.next() => {
                match forwarded {
                    ForwardedAgentEvent::Event(event, context) => {
                        let (source, source_fence_token, role, envelope, _durable_identity, _epoch) = *event;
                        let attributed_event = AttributedEvent {
                            source,
                            source_fence_token,
                            role,
                            envelope,
                        };
                        // Fan out to the structural mob events store. Today this is a
                        // no-op for attributed agent events (they don't carry mob/run/
                        // step fields), but the projection seam keeps the surface
                        // symmetric with the structural `MobEvent` subscriber and lets
                        // future code add attribution without touching this shape.
                        let _ = mob_events.project_attributed_event(&attributed_event).await;
                        let forwarded = forwarded_member_event_of(
                            attributed_event,
                            selections.of(&context.mob_id),
                        );
                        if context.enqueue(&event_tx, &first_text_ready, forwarded).await.is_err() {
                            break;
                        }
                    }
                    cut_off @ ForwardedAgentEvent::Abandoned { .. } => {
                        if let Some(gap) = selections.gap_marker_of(cut_off)
                            && enqueue_forwarded_member_event(&event_tx, &first_text_ready, gap, false).await.is_err()
                        {
                            break;
                        }
                    }
                    ForwardedAgentEvent::Closed(tracked_key, generation) => {
                        if tracked.close(&tracked_key, generation) {
                            subscribe_failures.remove(&tracked_key);
                        }
                        // A closure is itself the re-subscribe trigger: the
                        // member may still be live (stream lag/teardown race),
                        // and no machine transition is guaranteed to follow.
                        let handles = Box::pin(reconcile_agent_event_streams(&handle, &agent_mob_mcp_state, &mut tracked, &mut subscribe_failures, &mut streams, None)).await;
                        selections.note_streams(tracked.mobs_with_a_stream());
                        selections.read(&handle, &handles, agent_mob_mcp_state.as_deref()).await;
                        cadence.rebind(&handles);
                    }
                }
            }
            // The host's own event about a member takes the way the member's
            // events take, with its mob's selection.
            Some(event) = host_events.recv() => {
                let selection = selections.of(event.mob_id.as_str());
                let forwarded = forwarded_host_member_event(event, selection);
                if enqueue_forwarded_member_event(&event_tx, &first_text_ready, forwarded, false).await.is_err() {
                    break;
                }
            }
            () = cadence.wait(earliest_reconcile_deadline(&subscribe_failures, &tracked)) => {
                let handles = Box::pin(reconcile_agent_event_streams(&handle, &agent_mob_mcp_state, &mut tracked, &mut subscribe_failures, &mut streams, None)).await;
                selections.note_streams(tracked.mobs_with_a_stream());
                selections.read(&handle, &handles, agent_mob_mcp_state.as_deref()).await;
                cadence.rebind(&handles);
            }
        }
    }
}

/// Drain a second subscription set dedicated to identity health. Keeping this
/// task separate from console/event projection ensures a full user-facing
/// output channel cannot suppress permanent stream-loss detection.
async fn run_identity_stream_health_monitor(
    handle: MobHandle,
    agent_mob_mcp_state: Option<Arc<meerkat_mob_mcp::MobMcpState>>,
    identity_plane: crate::mob_handle_runtime::MobIdentityPlane,
    completion_ledger: Arc<HealthCompletionLedger>,
    binding_changes: tokio::sync::watch::Receiver<u64>,
) {
    let mut streams: SelectAll<TaggedAgentEventStream> = SelectAll::new();
    let mut tracked = AttachedStreams::default();
    let mut subscribe_failures: HashMap<TrackedAgentEventStream, SubscribeBackoff> = HashMap::new();
    // One typed wake beyond machine changes: an identity binding change. A
    // member is attached only once the identity runtime registered it, and
    // its subscription replays the actor's retained events from the first,
    // so the completion of a turn that ran before the attach is still read,
    // once, in order: credited by the next cursor read's drain or by this
    // stream, whichever claims it first in the completion ledger.
    let mut cadence =
        ReconcileCadence::new(&agent_mob_mcp_state).with_binding_changes(binding_changes);

    let handles = Box::pin(reconcile_agent_event_streams(
        &handle,
        &agent_mob_mcp_state,
        &mut tracked,
        &mut subscribe_failures,
        &mut streams,
        Some(&identity_plane),
    ))
    .await;
    cadence.rebind(&handles);
    // As in the forwarder: no child mob handle outlives the pass.
    drop(handles);

    loop {
        tokio::select! {
            Some(forwarded) = streams.next() => {
                match forwarded {
                    ForwardedAgentEvent::Event(event, _) => {
                        let (_, _, _, envelope, durable_identity, epoch) = *event;
                        let _credited = record_identity_turn_completion(
                            identity_plane.slot(),
                            &completion_ledger,
                            durable_identity.as_deref(),
                            epoch,
                            &envelope,
                        ).await;
                    }
                    // A predecessor actor cut off after the drain deadline:
                    // its unread completions are lost to the cursor, which
                    // under-counts (a waiter times out) rather than guesses.
                    ForwardedAgentEvent::Abandoned { .. } => {}
                    ForwardedAgentEvent::Closed(tracked_key, generation) => {
                        if tracked.close(&tracked_key, generation) {
                            subscribe_failures.remove(&tracked_key);
                        }
                        note_identity_stream_closed(
                            &tracked_key,
                            &identity_plane,
                            "live agent event stream closed permanently",
                        );
                        // Re-attach promptly after a closure; the attach must
                        // not wait for an unrelated machine transition.
                        let handles = Box::pin(reconcile_agent_event_streams(
                            &handle,
                            &agent_mob_mcp_state,
                            &mut tracked,
                            &mut subscribe_failures,
                            &mut streams,
                            Some(&identity_plane),
                        )).await;
                        cadence.rebind(&handles);
                    }
                }
            }
            () = cadence.wait(earliest_reconcile_deadline(&subscribe_failures, &tracked)) => {
                let handles = Box::pin(reconcile_agent_event_streams(
                    &handle,
                    &agent_mob_mcp_state,
                    &mut tracked,
                    &mut subscribe_failures,
                    &mut streams,
                    Some(&identity_plane),
                )).await;
                cadence.rebind(&handles);
            }
        }
    }
}

/// Returns the handles it enumerated (primary + child mobs) so the caller can
/// rebind its [`ReconcileCadence`] watchers to the same set.
async fn reconcile_agent_event_streams(
    handle: &MobHandle,
    agent_mob_mcp_state: &Option<Arc<meerkat_mob_mcp::MobMcpState>>,
    tracked: &mut AttachedStreams,
    subscribe_failures: &mut HashMap<TrackedAgentEventStream, SubscribeBackoff>,
    streams: &mut SelectAll<TaggedAgentEventStream>,
    identity_plane: Option<&crate::mob_handle_runtime::MobIdentityPlane>,
) -> Vec<MobHandle> {
    let primary_mob_id = handle.mob_id().to_string();
    let mut handles = vec![handle.clone()];
    if let Some(state) = agent_mob_mcp_state {
        handles.extend(
            Box::pin(state.mob_handles_snapshot())
                .await
                .unwrap_or_default()
                .into_iter()
                .filter_map(|(mob_id, child_handle)| {
                    if mob_id.as_str() == primary_mob_id {
                        None
                    } else {
                        Some(child_handle)
                    }
                }),
        );
    }

    let mut current: HashSet<TrackedAgentEventStream> = HashSet::new();
    for handle in &handles {
        let mob_id = handle.mob_id().to_string();
        for entry in handle.list_members_including_retiring().await {
            // Members without current machine-supplied binding atoms have no
            // live runtime stream to track; their stale streams age out.
            let Some((runtime_id, fence_token)) = entry.binding_atoms() else {
                continue;
            };
            let durable_identity = crate::member_comms_id::resolve_member_identity(
                handle,
                &entry.agent_identity,
                &entry.labels,
            )
            .map(std::borrow::Cow::into_owned);
            let identity_registered =
                identity_member_registered(&mob_id, durable_identity.as_deref(), identity_plane)
                    .await;
            // The health monitor serves the identity runtime's members only.
            // Avoid duplicating every ordinary/child-mob event stream.
            if identity_plane.is_some() && !identity_registered {
                continue;
            }
            current.insert(TrackedAgentEventStream {
                mob_id: mob_id.clone(),
                durable_identity,
                member_identity: entry.agent_identity.clone(),
                runtime_id,
                fence_token,
            });
        }
    }

    // Keys that left the roster stop being served. A stream of a known
    // actor stays accounted for until it closes (`AttachedStreams::depart`):
    // re-keyed below if its member was rebound onto that same live actor,
    // otherwise holding back the member's successor until it drained.
    let departed: Vec<TrackedAgentEventStream> = tracked
        .current
        .keys()
        .filter(|tracked_key| !current.contains(*tracked_key))
        .cloned()
        .collect();
    for tracked_key in departed {
        tracked.depart(&tracked_key, identity_plane.is_some());
    }
    // Drop backoff bookkeeping for members that have left the roster so the
    // map can't grow without bound across the runtime's lifetime.
    subscribe_failures.retain(|key, _| current.contains(key));
    tracked.retain_forwarded_for(&current);
    // The console forwarder tracks the exact actor incarnation so a revoked
    // predecessor's stream drains before its successor's; the identity
    // health monitor keeps its ordinary untracked streams. Both replay each
    // actor's retained events from the first, so a run that started before
    // the attach is still read from `RunStarted`.
    let console = identity_plane.is_none();

    for handle in &handles {
        let mob_id = handle.mob_id().to_string();
        for entry in handle.list_members_including_retiring().await {
            let identity = entry.agent_identity.clone();
            // No binding atoms means no live runtime to subscribe to.
            let Some((runtime_id, fence_token)) = entry.binding_atoms() else {
                continue;
            };
            let durable_identity = crate::member_comms_id::resolve_member_identity(
                handle,
                &entry.agent_identity,
                &entry.labels,
            )
            .map(std::borrow::Cow::into_owned);
            let identity_registered =
                identity_member_registered(&mob_id, durable_identity.as_deref(), identity_plane)
                    .await;
            if identity_plane.is_some() && !identity_registered {
                // An identity member the runtime has not registered yet is
                // attached by the binding wake's pass.
                continue;
            }
            let tracked_key = TrackedAgentEventStream {
                mob_id: mob_id.clone(),
                durable_identity,
                member_identity: identity.clone(),
                runtime_id,
                fence_token,
            };
            if let Some(attachment) = tracked.current.get_mut(&tracked_key) {
                // Served. A served stream whose actor was revoked (a
                // replacement kept the same binding atoms) keeps serving until
                // its close re-runs this pass: the successor is subscribed
                // only after the predecessor's last event, so no predecessor
                // event can follow the successor's first on the console,
                // which attributes lineage-less events to the identity's
                // current run. Bounded by the drain deadline.
                if attachment
                    .actor
                    .as_ref()
                    .is_some_and(|actor| !actor.is_live())
                {
                    attachment.hold(tokio::time::Instant::now());
                }
                continue;
            }

            // Only Active members have a live runtime delta stream to attach
            // to. A Retiring/Broken/Completed member can still carry stale
            // binding atoms (so `binding_atoms()` is Some) while its session
            // injector is already gone, which makes `subscribe_agent_events`
            // fail every reconcile tick — the source of the 4×/s forwarder
            // hot-loop. Such members are skipped here; their final events
            // arrive via the structural ledger / session-history backfill and
            // their streams age out once their binding leaves the roster.
            if !forwarder_should_subscribe(entry.status) {
                subscribe_failures.remove(&tracked_key);
                continue;
            }

            // Same ordering rule across a rebinding: a revoked predecessor's
            // stream for this member drains first, and its close re-runs
            // this pass.
            let owner = MemberStreamOwner::of(&tracked_key);
            if tracked.holds_departed(&owner) {
                let current_session = handle.resolve_bridge_session_id(&identity).await;
                if tracked.predecessor_draining(
                    &owner,
                    current_session.as_ref(),
                    tokio::time::Instant::now(),
                ) {
                    continue;
                }
            }

            // The member's session, observed together with this exact
            // binding, only when a departed stream could answer for it.
            let bound_session = if tracked.holds_departed(&owner) {
                match handle.resolve_bridge_session_id(&identity).await {
                    Some(candidate) if tracked.live_departed_for(&owner, &candidate).is_some() => {
                        match observe_bound_session(handle, &tracked_key).await {
                            Some(session_id) => Some(session_id),
                            // This member's binding or session moved while
                            // observing; the machine change that moved it
                            // re-runs this pass. Nothing is attached
                            // meanwhile, so a successor's stream never lands
                            // under a predecessor's binding.
                            None => continue,
                        }
                    }
                    _ => None,
                }
            } else {
                None
            };

            // Rebound onto the same live actor: move its stream to the new
            // binding, attributing its events from now on to it.
            if let Some(generation) = bound_session
                .as_ref()
                .and_then(|session_id| tracked.live_departed_for(&owner, session_id))
                && let Some(DepartedStream { attachment, .. }) =
                    tracked.departed.remove(&generation)
            {
                {
                    let mut attribution = lock_attribution(&attachment.attribution);
                    let mob_incarnation = attribution.mob_incarnation;
                    *attribution = StreamAttribution {
                        mob_incarnation,
                        ..StreamAttribution::new(tracked_key.clone(), entry.role.clone())
                    };
                }
                subscribe_failures.remove(&tracked_key);
                tracked.current.insert(tracked_key, attachment);
                continue;
            }

            // A member Core holds seated and not materialized in this process
            // (dormant, or waking while its wake runs) is not served yet: a
            // dormant member has no session actor, and a waking one may be
            // refused until its wake ends. It is skipped until Core holds it
            // live, with no command to the mob actor, no backoff and no
            // warning, whether its mob runs or is being torn down (a
            // teardown has nothing of it to attach). The end of its wake
            // changes the machine state, which runs this pass again, and the
            // subscription then replays the woken actor's events from its
            // first retained one (deduplicated by event id on the console),
            // so a lazily woken member or a run resumed at boot is read from
            // its start, at once. The teardown rule below parks a member that
            // is live when its mob stops.
            if handle.member_unmaterialized(&identity) {
                subscribe_failures.remove(&tracked_key);
                continue;
            }

            // Back off an Active member that keeps failing to subscribe (a
            // genuinely stuck injector), so even that case can't spin the log.
            // A member parked by its mob's teardown waits for the mob to run
            // again.
            let now = tokio::time::Instant::now();
            if let Some(backoff) = subscribe_failures.get(&tracked_key) {
                let held = match backoff.next_attempt {
                    Some(next_attempt) => now < next_attempt,
                    None => mob_is_stopping_or_stopped(handle),
                };
                if held {
                    continue;
                }
            }

            let role = entry.role.clone();

            // The health monitor replays only while a completion-cursor
            // drain credits what happened before its attach; without one a
            // replayed completion could satisfy a baseline read before it.
            let replay = console
                || identity_plane.is_some_and(|plane| {
                    plane
                        .attached()
                        .is_some_and(|runtime| runtime.has_pending_completion_drain())
                });
            let subscription =
                subscribe_agent_events_for_console_forwarder(handle, &identity, console, replay)
                    .await;
            match subscription {
                // Released, or still waking, after this pass found it
                // materialized: skipped as a member found unmaterialized
                // is, with nothing attached, and its wake runs this pass
                // again.
                Ok(ForwarderSubscription::NotMaterialized) => {
                    subscribe_failures.remove(&tracked_key);
                    continue;
                }
                Ok(ForwarderSubscription::Attached {
                    stream,
                    actor,
                    epoch,
                }) => {
                    subscribe_failures.remove(&tracked_key);
                    let forwarded = console.then(|| tracked.forwarded_for(&owner));
                    let attachment = attach_member_event_stream(
                        streams,
                        tracked_key.clone(),
                        role,
                        stream,
                        actor,
                        epoch,
                        forwarded,
                    );
                    lock_attribution(&attachment.attribution).mob_incarnation =
                        Some(handle.incarnation());
                    tracked.current.insert(tracked_key, attachment);
                }
                Err(error) => {
                    // The member's mob is tearing its members down (a
                    // shutdown stops the mob, then ends their sessions and
                    // its actor): the failure is the teardown. Park the
                    // member with no retry and nothing above debug until the
                    // mob runs again; identity repair does not count it.
                    if mob_is_stopping_or_stopped(handle) {
                        if identity_plane.is_none() {
                            tracing::debug!(
                                mob_id = %mob_id,
                                identity = %identity,
                                error = %error,
                                "meta agent event forwarder: subscribe failed while the member's \
                                 mob is stopping or stopped; not retrying until it runs again"
                            );
                        }
                        subscribe_failures
                            .entry(tracked_key)
                            .and_modify(|backoff| backoff.next_attempt = None)
                            .or_insert(SubscribeBackoff {
                                next_attempt: None,
                                consecutive_failures: 0,
                            });
                        continue;
                    }
                    // Usually a short-lived spawn/resume race while Meerkat
                    // finishes installing the session event injector. Retry
                    // with exponential backoff and warn only on the first
                    // failure. A bounded number of misses remains a spawn
                    // race; persistent loss is reported once, at the
                    // threshold, and Core owns the member, so nothing here
                    // repairs it.
                    let lost_key = tracked_key.clone();
                    let backoff =
                        subscribe_failures
                            .entry(tracked_key)
                            .or_insert(SubscribeBackoff {
                                next_attempt: Some(now),
                                consecutive_failures: 0,
                            });
                    // The identity health monitor runs this pass too: a
                    // member it cannot watch is logged like one the console
                    // forwarder cannot.
                    let watcher = if identity_plane.is_some() {
                        "identity_health_monitor"
                    } else {
                        "console_forwarder"
                    };
                    if backoff.consecutive_failures == 0 {
                        tracing::warn!(
                            mob_id = %mob_id,
                            identity = %identity,
                            watcher,
                            error = %error,
                            "meta agent event forwarder: failed to subscribe; will retry with backoff"
                        );
                    } else {
                        tracing::debug!(
                            mob_id = %mob_id,
                            identity = %identity,
                            watcher,
                            error = %error,
                            consecutive_failures = backoff.consecutive_failures,
                            "meta agent event forwarder: subscribe still failing; backing off"
                        );
                    }
                    backoff.next_attempt =
                        Some(now + subscribe_backoff_delay(backoff.consecutive_failures));
                    backoff.consecutive_failures = backoff.consecutive_failures.saturating_add(1);
                    if backoff.consecutive_failures == PERMANENT_STREAM_FAILURE_THRESHOLD
                        && let Some(identity_plane) = identity_plane
                    {
                        note_identity_stream_closed(
                            &lost_key,
                            identity_plane,
                            "live agent event stream remained unavailable after bounded retries",
                        );
                    }
                }
            }
        }
    }
    handles
}

/// The session `key`'s member is bound to, observed while the member's
/// Active binding is still `key`: the member's session is read before and
/// after its binding, and must not have moved in between. `None` when the
/// binding is no longer `key` or the member's session moved; the machine
/// change that moved it re-runs the reconciler. Only this member's own
/// state is compared, so unrelated machine traffic cannot void it.
/// Adoption and re-keying go through this, so a stream is never attributed
/// to a binding its session might not belong to.
async fn observe_bound_session(
    handle: &MobHandle,
    key: &TrackedAgentEventStream,
) -> Option<meerkat_core::types::SessionId> {
    let before = handle
        .resolve_bridge_session_id(&key.member_identity)
        .await?;
    let bound = handle
        .list_members_including_retiring()
        .await
        .into_iter()
        .any(|entry| {
            entry.agent_identity == key.member_identity
                && forwarder_should_subscribe(entry.status)
                && entry
                    .binding_atoms()
                    .is_some_and(|(runtime_id, fence_token)| {
                        runtime_id == key.runtime_id && fence_token == key.fence_token
                    })
        });
    let after = handle.resolve_bridge_session_id(&key.member_identity).await;
    (bound && after.as_ref() == Some(&before)).then_some(before)
}

/// A mob whose member event subscriptions fail, for the tests of a
/// subscription that cannot attach.
#[cfg(test)]
static FAIL_MEMBER_EVENT_SUBSCRIPTIONS_OF_MOB: std::sync::Mutex<Option<String>> =
    std::sync::Mutex::new(None);

/// What the forwarder's subscription of one member answers.
enum ForwarderSubscription {
    /// The member's stream, the actor incarnation it belongs to (console
    /// forwarder only) and its sequence space.
    Attached {
        stream: EventStream,
        actor: Option<meerkat_session::LiveSessionActorWitness>,
        epoch: Option<meerkat_core::comms::SessionEventEpoch>,
    },
    /// The member was not materialized when the subscription was opened: it
    /// was released, or was still waking, after the pass found it
    /// materialized, so the subscription would attach only at its wake.
    NotMaterialized,
}

async fn subscribe_agent_events_for_console_forwarder(
    handle: &MobHandle,
    identity: &AgentIdentity,
    console: bool,
    replay: bool,
) -> Result<ForwarderSubscription, meerkat_mob::MobError> {
    #[cfg(test)]
    if FAIL_MEMBER_EVENT_SUBSCRIPTIONS_OF_MOB
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_deref()
        == Some(handle.mob_id().as_str())
    {
        return Err(meerkat_mob::MobError::Internal(
            "member event subscription failed (test)".to_string(),
        ));
    }
    // Keep the console forwarder on the same authoritative subscription path
    // as `/agents/{id}/events`. The observation shortcut can lag the actor's
    // runtime-member projection in identity-first/runtime-backed packs, which
    // leaves the console with only session-history backfill while direct agent
    // SSE streams live deltas correctly.
    //
    // Meerkat retains each actor incarnation's recent events, so replaying
    // from the earliest retained one covers a run that started before this
    // attach (a restored member's first run included); a gap beyond the
    // retained window arrives as meerkat's typed `StreamTruncated` marker.
    let cursor = if replay {
        meerkat_core::comms::SessionEventCursor::Earliest
    } else {
        meerkat_core::comms::SessionEventCursor::Live
    };
    let subscription = handle.subscribe_agent_events_from(identity, cursor).await?;
    // Opened while the member was not materialized (released, or still
    // waking, after the pass found it materialized), the subscription would
    // attach only at the member's wake. The pass skips such a member, and
    // the end of its wake runs the pass again; dropping the subscription
    // ends its wait.
    if subscription.attached_epoch.is_some() {
        return Ok(ForwarderSubscription::NotMaterialized);
    }
    // The identity health monitor does not hold successors back, so it
    // leaves the actor untracked (its departed streams are cut off instead).
    let actor = if console { subscription.actor } else { None };
    Ok(ForwarderSubscription::Attached {
        stream: subscription.stream,
        actor,
        epoch: subscription.epoch,
    })
}

/// Streaming subscription against the meerkat mob event ledger. Each
/// projected envelope's cursor is the upstream `MobEvent.cursor`; after
/// projection the cursor is checkpointed via `persistent_metadata` so
/// the next runtime instance can resume from where this one left off.
///
/// Resume semantics on startup:
/// - persisted cursor present → `subscribe_after(cursor)`. On
///   `MobError::StaleEventCursor` (the ledger has been truncated past
///   our checkpoint) the task logs a warning and falls through to a
///   fresh subscription, as with no persisted cursor.
/// - no persisted cursor → `subscribe()` (latest, no replay) for a reader
///   that writes no record of a kickoff. A reader that writes them begins a
///   bounded number of events before the latest and does nothing with that
///   tail but write the kickoff records in it
///   ([`subscribe_with_no_place`]).
///
/// Exits when the upstream `event_rx` closes (machine destroyed) or
/// when subscription setup fails after a stale-cursor fallback.
///
/// The creates the private-owner record admitted so far are noted here,
/// when the task is made and before it runs: `handle` is the mob that
/// holds its id now, and a row this task shows after a create was admitted
/// under that id is an earlier mob's
/// ([`crate::private_owners::PrivateOwners::observe_mob_event_since`]).
///
/// This form is given no part of work orders and is what rows of the
/// reader call; a launch calls the form that takes that part.
#[cfg(test)]
pub(crate) fn run_mob_events_subscription(
    handle: MobHandle,
    store: MobEventsStore,
    persistent_metadata: Arc<dyn PersistentMetadataStore>,
    idle_retire_overrides: Option<crate::mob_handle_runtime::ImplicitDelegateRetirementOverrides>,
    private_owners: crate::private_owners::PrivateOwners,
    speaks_for_composition: bool,
) -> impl std::future::Future<Output = ()> + Send {
    // No part of work orders is given: the end of a member's seat asks
    // no carrier for a pass. And no Console events: no record of a member's
    // kickoff is written.
    run_mob_events_subscription_of_a_host(
        handle,
        store,
        persistent_metadata,
        idle_retire_overrides,
        private_owners,
        speaks_for_composition,
        work_order_exchange_host::WorkOrderHostSlot::default(),
        None,
    )
}

/// [`run_mob_events_subscription`] with `kickoff_records`, where the
/// records of the members' kickoffs are written, and nothing else of a
/// launch: what the rows of a member's kickoff record call.
#[cfg(test)]
pub(crate) fn run_mob_events_subscription_with_kickoff_records(
    handle: MobHandle,
    store: MobEventsStore,
    persistent_metadata: Arc<dyn PersistentMetadataStore>,
    speaks_for_composition: bool,
    kickoff_records: member_kickoff_frame::KickoffRecords,
) -> impl std::future::Future<Output = ()> + Send {
    run_mob_events_subscription_of_a_host(
        handle,
        store,
        persistent_metadata,
        None,
        crate::private_owners::PrivateOwners::default(),
        speaks_for_composition,
        work_order_exchange_host::WorkOrderHostSlot::default(),
        Some(kickoff_records),
    )
}

/// The reader of a mob's events for a mob of a launch, which has a part of
/// work orders, bound in the slot `work_orders` now or later: the end of a
/// member's seat also asks that part's carrier for a pass
/// ([`carry_for_an_ended_seat`]). The creates admitted so far are noted
/// here, when the task is made and before it runs.
///
/// `kickoff_records` is where the records of the members' kickoffs are
/// written: the Console events of the reader's mob. Where the launch speaks
/// for its composition, each record becomes one event of them
/// ([`member_kickoff_frame::record_member_kickoff`]).
#[allow(clippy::too_many_arguments)]
fn run_mob_events_subscription_of_a_host(
    handle: MobHandle,
    store: MobEventsStore,
    persistent_metadata: Arc<dyn PersistentMetadataStore>,
    idle_retire_overrides: Option<crate::mob_handle_runtime::ImplicitDelegateRetirementOverrides>,
    private_owners: crate::private_owners::PrivateOwners,
    speaks_for_composition: bool,
    work_orders: work_order_exchange_host::WorkOrderHostSlot,
    kickoff_records: Option<member_kickoff_frame::KickoffRecords>,
) -> impl std::future::Future<Output = ()> + Send {
    let admitted_at_start = private_owners.creates_admitted();
    run_mob_events_subscription_since(
        handle,
        store,
        persistent_metadata,
        idle_retire_overrides,
        private_owners,
        speaks_for_composition,
        admitted_at_start,
        work_orders,
        kickoff_records,
    )
}

/// The subscription of a reader that has no place of its own in the
/// journal: none is stored for it, or the stored one lies past the
/// journal's end. With it, the journal's end as it stood when the reader
/// began: the events up to there are the reader's tail.
///
/// A reader that writes the records of its members' kickoffs begins
/// [`member_kickoff_frame::KICKOFF_TAIL_EVENTS`] before that end, so that a
/// kickoff the mob recorded before the reader's subscription stood still
/// has its frame. A reader that writes none begins at the end and has no
/// tail.
async fn subscribe_with_no_place(
    events: &meerkat_mob::runtime::MobEventsView,
    kickoff_records: Option<&member_kickoff_frame::KickoffRecords>,
) -> Result<(meerkat_mob::MobEventsSubscription, u64), MobError> {
    let Some(kickoff_records) = kickoff_records else {
        return Ok((events.subscribe().await?, 0));
    };
    let end = events.latest_cursor().await?;
    let subscription = events
        .subscribe_after(kickoff_tail_start(end, kickoff_records))
        .await?;
    Ok((subscription, end))
}

// The cursor a reader that writes the records of its members' kickoffs and
// has no place of its own subscribes after, `end` being the journal's end
// as it stood: its tail's events before that end.
fn kickoff_tail_start(end: u64, kickoff_records: &member_kickoff_frame::KickoffRecords) -> u64 {
    end.saturating_sub(kickoff_records.tail_events())
}

// The subscription of a reader that has no place of its own in the journal,
// with the end of its tail and the cursor the subscription began after.
struct BegunWithNoPlace {
    subscription: meerkat_mob::MobEventsSubscription,
    tail_end: u64,
    began_after: u64,
}

// `subscribe_with_no_place`, with the cursor the subscription began after.
// A reader whose subscription ends before it showed an event reads on from
// that cursor: it is shown what the ended subscription would have shown it,
// and its tail stays the tail it began with.
async fn begin_with_no_place(
    events: &meerkat_mob::runtime::MobEventsView,
    kickoff_records: Option<&member_kickoff_frame::KickoffRecords>,
) -> Result<BegunWithNoPlace, MobError> {
    let Some(kickoff_records) = kickoff_records else {
        // A reader that writes no record of a kickoff subscribes at the
        // journal's end as it stands at its subscribe, and the subscribe
        // does not say where that was. The end is read first: the
        // subscription begins at this cursor or after it, so reading on
        // from it shows every event the subscription would have shown, and
        // an event written between the two reads as well.
        let end_before = events.latest_cursor().await?;
        let (subscription, tail_end) = subscribe_with_no_place(events, None).await?;
        return Ok(BegunWithNoPlace {
            subscription,
            tail_end,
            began_after: end_before,
        });
    };
    let (subscription, tail_end) = subscribe_with_no_place(events, Some(kickoff_records)).await?;
    Ok(BegunWithNoPlace {
        subscription,
        tail_end,
        began_after: kickoff_tail_start(tail_end, kickoff_records),
    })
}

/// [`run_mob_events_subscription_of_a_host`], with the creates noted when
/// the task was made.
#[allow(clippy::too_many_arguments)]
async fn run_mob_events_subscription_since(
    handle: MobHandle,
    store: MobEventsStore,
    persistent_metadata: Arc<dyn PersistentMetadataStore>,
    idle_retire_overrides: Option<crate::mob_handle_runtime::ImplicitDelegateRetirementOverrides>,
    private_owners: crate::private_owners::PrivateOwners,
    speaks_for_composition: bool,
    admitted_at_start: crate::private_owners::CreatesAdmitted,
    work_orders: work_order_exchange_host::WorkOrderHostSlot,
    kickoff_records: Option<member_kickoff_frame::KickoffRecords>,
) {
    let mob_id = handle.mob_id().as_str().to_string();
    let resume_cursor = match persistent_metadata.get_subscription_cursor(&mob_id).await {
        Ok(value) => value,
        Err(err) => {
            tracing::warn!(
                mob_id = %mob_id,
                error = %err,
                "mob_events subscription: failed to read persisted cursor; resuming from latest"
            );
            None
        }
    };

    // The Console log is the authoritative launch's: a candidate launch
    // writes no record of a kickoff into it, at the journal's tail or after.
    let kickoff_records = kickoff_records.filter(|_| speaks_for_composition);
    let events = handle.events();
    // The journal's end as it stood when a reader with no place of its own
    // began: the events up to it are its tail. A reader that reads on from
    // its stored place has none.
    let mut tail_end = 0;
    // The cursor the reader reads on from when it subscribes: its stored
    // place at first, then the cursor of the last event a subscription
    // showed it. A reader with no stored place has none until its first
    // subscription stands; from then on, and until an event is shown, it is
    // the cursor that subscription began after.
    //
    // A subscription ends when a read of the journal fails under it (the
    // mob's subscription stops at its first failed read) or the journal's
    // live feed closes, and a subscribe is refused while the journal does
    // not answer. The mob is still the runtime's then and writes its later
    // events to the journal, so the reader subscribes again, after a pause,
    // and reads on: every event after that cursor is shown once, in the
    // journal's order. The reader ends when its task is ended: at the close
    // of the mob's entry, or at shutdown.
    let mut read_on_from = resume_cursor;
    let mut pause = MOB_EVENTS_RESUBSCRIBE_FIRST_PAUSE;
    let mut outage_logged = false;

    // A launch that does not speak for its composition (a candidate) is
    // shown the mob's events and moves nothing with them in the metadata
    // store, which is the store of the launch that does. It writes its
    // event cursor for none of them, so that launch is shown each of them
    // at its next start: the end of a member private to a person, which a
    // candidate only holds, among them. And it releases no idle-retire
    // opt-in: that launch's own pump releases it when it is shown the event.
    let mut cursor_left_logged = false;
    loop {
        // `Ok(None)`: the reader has no place of its own. None is stored
        // for it, or the one it has lies past the journal's end.
        let with_its_place = match read_on_from {
            Some(cursor) => match events.subscribe_after(cursor).await {
                Ok(subscription) => Ok(Some(subscription)),
                Err(MobError::StaleEventCursor {
                    after_cursor,
                    latest_cursor,
                }) => {
                    tracing::warn!(
                        mob_id = %mob_id,
                        after_cursor,
                        latest_cursor,
                        "mob_events subscription: persisted cursor is past ledger frontier; resuming at latest"
                    );
                    // That cursor is no place in this journal: a further
                    // attempt does not ask for it again.
                    read_on_from = None;
                    Ok(None)
                }
                Err(err) => Err(err),
            },
            None => Ok(None),
        };
        let subscribed = match with_its_place {
            Ok(Some(subscription)) => Ok(subscription),
            Ok(None) => begin_with_no_place(&events, kickoff_records.as_ref())
                .await
                .map(|begun| {
                    tail_end = begun.tail_end;
                    read_on_from = Some(begun.began_after);
                    begun.subscription
                }),
            Err(err) => Err(err),
        };
        let mut subscription = match subscribed {
            Ok(subscription) => subscription,
            Err(err) => {
                if !outage_logged {
                    outage_logged = true;
                    tracing::warn!(
                        mob_id = %mob_id,
                        error = %err,
                        "mob_events subscription: a subscribe was refused; the reader tries \
                         again until the journal answers"
                    );
                }
                tokio::time::sleep(pause).await;
                pause = (pause * 2).min(MOB_EVENTS_RESUBSCRIBE_LONGEST_PAUSE);
                continue;
            }
        };
        while let Some(event) = subscription.event_rx.recv().await {
            if outage_logged {
                outage_logged = false;
                tracing::info!(
                    mob_id = %mob_id,
                    cursor = event.cursor,
                    "mob_events subscription: the reader is shown the mob's events again"
                );
            }
            pause = MOB_EVENTS_RESUBSCRIBE_FIRST_PAUSE;
            read_on_from = Some(event.cursor);
            // The tail of a reader with no place of its own: events the mob
            // recorded before the reader began. The reader does one thing with
            // them, which is to write the records of kickoffs among them, each
            // once by its place. Nothing else of the reader is shown them, and
            // they do not move its stored place: they were never its to read on
            // from, and its next start without a place reads them again.
            if event.cursor <= tail_end {
                if let Some(kickoff_records) = kickoff_records.as_ref() {
                    kickoff_records.record(&handle, &event).await;
                }
                continue;
            }
            let envelope = store.project_mob_event(&event).await;
            // Idle-retire opt-ins follow the members they were set for: a
            // retirement from ANY surface (hand retire, operator retire, reset,
            // destroy) releases the opt-in bound to exactly the retired session.
            if speaks_for_composition && let Some(overrides) = idle_retire_overrides.as_ref() {
                overrides.observe_mob_event(&mob_id, &event).await;
            }
            // The end of a member's seat asks the carrier of work orders
            // between two mobs for a pass: an order that names the seat ends
            // then, and no timer looks for it.
            carry_for_an_ended_seat(&handle, &work_orders, &event);
            // What follows the end of a member private to a person is done, or
            // held for the composition's follower, before the cursor moves past
            // the event: a durable cursor shows the event again after a stop in
            // between.
            let _held = private_owners
                .observe_mob_event_since(&handle, &event, &admitted_at_start)
                .await;
            if !speaks_for_composition {
                if !cursor_left_logged {
                    cursor_left_logged = true;
                    tracing::warn!(
                        mob_id = %mob_id,
                        cursor = envelope.cursor,
                        "candidate launch census: the mob event cursor is not written; the events \
                         this launch is shown, from this one on, are shown again to the \
                         authoritative launch at its next start"
                    );
                }
                continue;
            }
            // The record of a member's kickoff is an event of the mob's Console
            // events, written before the cursor moves past it: a stop in between
            // shows the reader the record again, and it is then written once all
            // the same, by the place in the journal its event's id names. A
            // candidate launch never comes here: the Console log is the
            // authoritative launch's.
            if let Some(kickoff_records) = kickoff_records.as_ref() {
                kickoff_records.record(&handle, &event).await;
            }
            if let Err(err) = persistent_metadata
                .set_subscription_cursor(&mob_id, envelope.cursor)
                .await
            {
                tracing::warn!(
                    mob_id = %mob_id,
                    cursor = envelope.cursor,
                    error = %err,
                    "mob_events subscription: failed to persist cursor; continuing"
                );
            }
        }
        if !outage_logged {
            outage_logged = true;
            tracing::warn!(
                mob_id = %mob_id,
                read_on_from = ?read_on_from,
                "mob_events subscription: the subscription ended under the reader; it \
                 subscribes again and reads on from the last event it was shown"
            );
        }
        tokio::time::sleep(pause).await;
        pause = (pause * 2).min(MOB_EVENTS_RESUBSCRIBE_LONGEST_PAUSE);
    }
}

// The reader of a mob's journal pauses before it subscribes again: this long
// after the first subscription that ended or subscribe that was refused, and
// twice as long after each further one in a row, up to the longest pause. An
// event the reader is shown puts the pause back to the first.
const MOB_EVENTS_RESUBSCRIBE_FIRST_PAUSE: Duration = Duration::from_millis(250);
const MOB_EVENTS_RESUBSCRIBE_LONGEST_PAUSE: Duration = Duration::from_secs(5);

/// How long the pass asked for at a seat's end waits for the mob to say
/// that the seat ended. A mob writes the event of a seat's end first, then
/// publishes its machine's state, and takes the member off its roster (or
/// puts the next placement on it) after that; until its roster shows the
/// end, the mob's own answer about the seat is that it stands, or nothing
/// while the roster is being written. The wait is woken by each state the
/// mob publishes, which it also does after a change of its roster, and
/// polls nothing; a pass asked for at this bound is asked for all the same.
const SEAT_END_PUBLICATION_WAIT: Duration = Duration::from_secs(30);

/// Ask the carrier of work orders between two mobs for a pass where
/// `event` says that a seat of `handle`'s mob ended: a member's retirement
/// reached the mob's record (a plain retirement, that of the incarnation a
/// new placement replaces, and that of a spawn that was undone), a member
/// was reset to a new generation, or the mob was reset. Every other event
/// asks for nothing: the start of a retirement ends no seat, and a new
/// placement follows the retirement that did.
///
/// `work_orders` is read now: the launch binds its part of work orders
/// after the launch mob's reader of events is made. A launch with no such
/// part asks nobody. The pass is asked for off this call, once the mob
/// itself says that the seat its event names ended
/// ([`the_mob_says_the_seat_ended`]), and reads the seat's end itself from
/// the host's answers: an event that is shown again after a restart, and
/// one for a seat no order names, end nothing. A reset of the mob names no
/// seat and is asked for at once: the mob retires each of its members
/// first, each with an event of its own, so that pass is one more prompt.
fn carry_for_an_ended_seat(
    handle: &MobHandle,
    work_orders: &work_order_exchange_host::WorkOrderHostSlot,
    event: &meerkat_mob::MobEvent,
) {
    // The seat that ended: the member, and the generation it held (for a
    // reset, the one it left).
    let seat = match &event.kind {
        meerkat_mob::MobEventKind::MemberRetired {
            agent_identity,
            generation,
            ..
        } => Some((agent_identity.clone(), *generation)),
        meerkat_mob::MobEventKind::MemberReset {
            agent_identity,
            previous_generation,
            ..
        } => Some((agent_identity.clone(), *previous_generation)),
        meerkat_mob::MobEventKind::MobReset => None,
        _ => return,
    };
    let Some(host) = work_orders.get().cloned() else {
        return;
    };
    let handle = handle.clone();
    tokio::spawn(async move {
        if let Some((member, generation)) = seat {
            the_mob_says_the_seat_ended(&handle, &host, &member, generation).await;
        }
        host.carry_soon_for_an_ended_seat();
    });
}

/// Wait until the mob of `handle` says that the seat `member` held at
/// `generation` ended, for at most [`SEAT_END_PUBLICATION_WAIT`].
///
/// What is read is the mob's own answer for that seat
/// ([`MobHandle::member_generation_ended`]), the one the host's answer to
/// a pass is made of. It is read when this starts and again after each
/// state the mob publishes: the answer turns to "ended" when the mob's
/// roster shows the end, and the mob publishes after it changed its
/// roster. The publications are watched from before the first read, so
/// one that falls between a read and the wait wakes the wait. Nothing is
/// polled, and no timer looks for a seat that ended.
///
/// It returns, and the pass is then asked for, where the seat ended; where
/// the mob's record does not say, which a later read would answer the
/// same; where the mob is gone; and at the bound. An answer of a kind this
/// host does not know ends the wait no sooner than a seat that still
/// stands: the next publication is waited for. A pass asked for at the
/// bound that reads no end writes nothing, and the next pass any moved
/// order or the operator's apply starts makes up for it.
async fn the_mob_says_the_seat_ended(
    handle: &MobHandle,
    host: &work_order_exchange_host::WorkOrderHost,
    member: &AgentIdentity,
    generation: meerkat_mob::ids::Generation,
) {
    let mut published = handle.machine_state_changes();
    let bound = tokio::time::Instant::now() + SEAT_END_PUBLICATION_WAIT;
    loop {
        match handle.member_generation_ended(member, generation) {
            // Ended; or the mob's record does not say, which a later read
            // would answer the same.
            meerkat_mob::MemberGenerationEnd::Ended
            | meerkat_mob::MemberGenerationEnd::CannotTell => return,
            // The roster still holds the member in that seat, or is being
            // written at this moment: wait for what the mob publishes next.
            meerkat_mob::MemberGenerationEnd::Stands
            | meerkat_mob::MemberGenerationEnd::RosterChanging => {
                host.waits_for_a_seats_end();
            }
            // An answer of a kind this host does not know says neither
            // that the seat ended nor that the mob's record does not say:
            // wait for what the mob publishes next and read again, up to
            // the bound.
            _ => {
                host.waits_for_a_seats_end();
            }
        }
        tokio::select! {
            changed = published.changed() => {
                if changed.is_err() {
                    return;
                }
            }
            () = tokio::time::sleep_until(bound) => return,
        }
    }
}

/// How often the actor-loop probe sends its round trip.
const ACTOR_LOOP_PROBE_INTERVAL: Duration = Duration::from_mins(1);

/// How long one probe round trip may go unanswered before the stall pages.
///
/// Unlike the delivery path's admission budget (`identity_first/bridge.rs`,
/// 600s), which must stay wide because firing it drops a delivery, a probe
/// timeout drops nothing — it only names the stall — so it can afford to be
/// aggressive. The probe's handler is a pure in-memory phase read whose
/// healthy latency is microseconds; 30s therefore cannot fire because the
/// READ is slow, only because the read is queued behind a handler that has
/// not yet RETURNED.
///
/// That is deliberately weaker than "blocked". A handler that has not
/// returned may be wedged, or may be doing legitimate long work — a member
/// revival, a large replay, a compaction, a storage migration. The probe
/// cannot tell those apart, because `QueryPhase` rides the same serialized
/// loop it is watching, so its round trip measures "time to drain everything
/// queued ahead", not health. Note the scale this sits at: the same system
/// treats a 600s in-flight admission as normal (`BRIDGE_ACTOR_ADMISSION_BUDGET`),
/// which is 20x this budget, so a busy loop can cross 30s without anything
/// being wrong. Widening the budget is NOT the fix — it would only move the
/// same ambiguity — and one such long command has already been suppressed by
/// hand (`lifecycle.rs` aborts the probe on shutdown so an intentional
/// shutdown stall cannot page). The real discriminator is whether the loop
/// made PROGRESS while the probe waited, which needs a monotonic
/// command-completion counter on meerkat's mob actor; meta cannot observe
/// it from here. Until that exists, the stall is an OPEN INCIDENT rather
/// than a verdict: it is closed by the correlated
/// [`ErrorEvent::ActorLoopRecovered`], and a receiver decides severity from
/// how long the incident stays open on its own clock.
const ACTOR_LOOP_PROBE_BUDGET: Duration = Duration::from_secs(30);

/// Effective probe interval: `META_ACTOR_LOOP_PROBE_INTERVAL_SECS`
/// overrides the default, clamped to [1, 3600] seconds (the same knob idiom
/// as `META_BRIDGE_ACTOR_ADMISSION_SECS`).
fn actor_loop_probe_interval() -> Duration {
    parse_probe_secs(
        std::env::var("META_ACTOR_LOOP_PROBE_INTERVAL_SECS")
            .ok()
            .as_deref(),
        ACTOR_LOOP_PROBE_INTERVAL,
    )
}

/// Effective probe budget: `META_ACTOR_LOOP_PROBE_BUDGET_SECS` overrides
/// the default, clamped to [1, 3600] seconds.
fn actor_loop_probe_budget() -> Duration {
    parse_probe_secs(
        std::env::var("META_ACTOR_LOOP_PROBE_BUDGET_SECS")
            .ok()
            .as_deref(),
        ACTOR_LOOP_PROBE_BUDGET,
    )
}

fn parse_probe_secs(raw: Option<&str>, default: Duration) -> Duration {
    raw.and_then(|value| value.trim().parse::<u64>().ok())
        .map(|secs| Duration::from_secs(secs.clamp(1, 3600)))
        .unwrap_or(default)
}

/// Which observations on a probe round trip mean "the actor terminated".
///
/// A fail-stopped actor closes `command_rx`; the parked probe then resolves
/// with `ActorCommandChannelClosed` (or `ActorReplyChannelClosed` when the
/// reply side was dropped). meerkat 0.8.33's `MobHandle::status` additionally
/// launders both variants into `MobError::Internal("<variant text>; last
/// actor-published phase is Running, ...")` whenever the phase watch is not
/// terminal, so the typed variant is matched first and the laundered text
/// second. Anything else (a typed scope denial, a lifecycle refusal) is a
/// LIVE loop that answered, and stays out of this classification.
fn actor_terminated_detail(result: &Result<MobState, MobError>) -> Option<String> {
    let error = match result {
        Ok(_) => return None,
        Err(error) => error,
    };
    match error {
        MobError::ActorCommandChannelClosed | MobError::ActorReplyChannelClosed => {
            Some(error.to_string())
        }
        MobError::Internal(text)
            if text.contains(&MobError::ActorCommandChannelClosed.to_string())
                || text.contains(&MobError::ActorReplyChannelClosed.to_string()) =>
        {
            Some(text.clone())
        }
        _ => None,
    }
}

/// Actor-loop liveness probe.
///
/// meerkat's mob actor is ONE serialized command loop: a handler that blocks
/// freezes every member's dispatch behind it, and the only existing witness
/// is the delivery path's admission budget — which fires only if a delivery
/// happens to be waiting. If nobody waits, nobody learns. This probe is the
/// unconditional waiter: every `interval` it sends the cheapest round trip
/// the handle exposes (`QueryPhase`, an O(1) in-memory phase read) and pages
/// `ErrorEvent::ActorLoopStalled` when the reply does not arrive within
/// `budget`.
///
/// At most ONE probe is ever outstanding: on timeout the task stays parked
/// on the SAME round trip until the loop drains it, rather than stacking
/// further commands onto a stalled actor (uncapped retry loops already
/// amplify channel pressure there; the probe must never join them). When the
/// parked round trip finally resolves, recovery is emitted as
/// [`ErrorEvent::ActorLoopRecovered`], correlated to the stall by `stall_id`.
///
/// That variant amends a previously stated invariant — `ErrorEvent` used to
/// have no recovery precedent, on the reasoning that every variant names a
/// failure and the hook is a paging channel. An open-only paging channel is
/// not decidable: a receiver that pages on a stall can never close the
/// incident it opened, so it can only escalate. The resolution is filtered
/// out of error-level logging by the default sink, and unaware consumers see
/// it fall into the `_` arm `#[non_exhaustive]` already forces.
///
/// THE CORRELATED PAIR PLUS THE RECEIVER'S OWN CLOCK IS THE DISCRIMINATOR.
/// An open `stall_id` with no matching resolution after ten minutes is a
/// wedged loop; one closed after fifty seconds was a busy loop. That is a
/// complete decision procedure using only what this emitter already sends,
/// which is why the missing progress counter is an IMPROVEMENT rather than a
/// missing piece: it would let the probe skip PAGING for the busy case at
/// all, whereas today the receiver pages first and decides after. Better,
/// but strictly an optimization of a decision the receiver can already make.
///
/// Note what the counters can and cannot say. Because the probe parks on the
/// SAME round trip rather than starting a new one, a genuinely wedged loop
/// pages exactly once and never gets another cycle, so no counter can climb;
/// a merely slow loop recovers and stalls again, so it is the slow case that
/// accumulates. `prior_resolved_stalls` is therefore chronic-busyness
/// evidence, and "wedged" is the absence of a resolution, measured by the
/// receiver's own clock — not by any count this emitter could produce.
///
/// The probe treats a completion within budget, `Ok` or a typed error the
/// actor ANSWERED with, as a live loop: it measures whether the loop drains,
/// not whether the mob is healthy. The one exception is a channel-closed
/// error ([`actor_terminated_detail`]): that is not the loop answering, it is
/// the loop being gone. It is emitted as [`ErrorEvent::ActorLoopTerminated`],
/// never as a recovery (a 2026-09-04 production incident read exactly such a resolution as
/// `actor_loop_recovered` while every later send failed instantly), the
/// shared [`ActorLoopHealth`] is marked terminated so deliveries fail fast,
/// and the probe ends: there is no loop left to watch and nothing in this
/// process can restart it. A terminal phase reply
/// (`Stopped`/`Completed`/`Destroyed`) also ends the probe.
///
/// Every verdict is mirrored into `health`, the seam the delivery path reads:
/// stalled on page, live on the correlated resolution, terminated on a closed
/// channel.
///
/// [`ActorLoopHealth`]: crate::actor_loop_health::ActorLoopHealth
async fn run_actor_loop_probe<P, F>(
    mut probe: P,
    error_hook: SharedErrorHook,
    health: Arc<crate::actor_loop_health::ActorLoopHealth>,
    interval: Duration,
    budget: Duration,
) where
    P: FnMut() -> F,
    F: Future<Output = Result<MobState, MobError>>,
{
    // Correlates each stall with the resolution that closes it, and counts
    // the stalls that have already resolved. Task-local: one probe per
    // runtime, so no shared counter is needed.
    let mut next_stall_id: u64 = 1;
    let mut resolved_stalls: u64 = 0;
    loop {
        tokio::time::sleep(interval).await;
        let started = tokio::time::Instant::now();
        let round_trip = probe();
        tokio::pin!(round_trip);
        let result = match tokio::time::timeout(budget, &mut round_trip).await {
            Ok(result) => result,
            Err(_) => {
                let stall_id = next_stall_id;
                next_stall_id += 1;
                health.mark_stalled(stall_id);
                fire_error_hook(
                    &error_hook,
                    ErrorEvent::ActorLoopStalled {
                        // Measured, not the configured budget echoed back: a
                        // field that looks like data must be data. At page
                        // time this necessarily reads ~= the budget (we page
                        // the instant it expires), so it is a truthfulness
                        // fix rather than new information — the informative
                        // elapsed is `ActorLoopRecovered::stalled_for_secs`.
                        probe_waited_secs: started.elapsed().as_secs(),
                        detail: format!(
                            "QueryPhase probe round trip unanswered after {}s; the mob actor \
                             is one serialized command loop, so every member's dispatch is \
                             queued behind whatever is blocking it; the probe stays parked on \
                             this round trip and will not stack another. THIS STALL PAGES \
                             ONCE: no further stall events will be emitted for it, so silence \
                             is NOT recovery — hold the incident open until an \
                             actor_loop_recovered arrives with stall_id {}",
                            budget.as_secs(),
                            stall_id
                        ),
                        stall_id: Some(stall_id),
                        prior_resolved_stalls: Some(resolved_stalls),
                    },
                );
                // Park on the SAME round trip until the loop drains it.
                let result = round_trip.await;
                if let Some(detail) = actor_terminated_detail(&result) {
                    // The parked command did not drain; the actor died under
                    // it. Say so, and never call it a recovery.
                    health.mark_terminated(Some(stall_id), detail.clone());
                    tracing::error!(
                        stall_id,
                        stalled_for_secs = started.elapsed().as_secs(),
                        detail = %detail,
                        "mob actor loop TERMINATED while stall {stall_id} was open: the actor \
                         command channel closed, so the loop did not recover and cannot \
                         recover in this process; every delivery will now fail fast; the \
                         process must restart"
                    );
                    fire_error_hook(
                        &error_hook,
                        ErrorEvent::ActorLoopTerminated {
                            stall_id: Some(stall_id),
                            detail,
                        },
                    );
                    break;
                }
                resolved_stalls += 1;
                health.mark_recovered(stall_id);
                // The receiver opened an incident on the stall above; this is
                // the only thing that lets it close that incident rather than
                // escalate forever.
                fire_error_hook(
                    &error_hook,
                    ErrorEvent::ActorLoopRecovered {
                        stall_id,
                        stalled_for_secs: started.elapsed().as_secs(),
                    },
                );
                result
            }
        };
        if let Some(detail) = actor_terminated_detail(&result) {
            // A closed channel on a fresh round trip: the loop is gone
            // without ever having stalled from this probe's point of view.
            health.mark_terminated(None, detail.clone());
            tracing::error!(
                detail = %detail,
                "mob actor loop TERMINATED: the actor command channel closed; every delivery \
                 will now fail fast; the process must restart"
            );
            fire_error_hook(
                &error_hook,
                ErrorEvent::ActorLoopTerminated {
                    stall_id: None,
                    detail,
                },
            );
            break;
        }
        if matches!(
            result,
            Ok(MobState::Stopped | MobState::Completed | MobState::Destroyed)
        ) {
            break;
        }
    }
}

/// Project a forwarded member event for the drain: the wire envelope plus
/// any drain-side alert extracted while the member event is still typed.
/// The event is of the launch selection ([`forwarded_member_event_of`]).
#[cfg(test)]
fn forwarded_member_event(attributed: AttributedEvent) -> ForwardedMemberEvent {
    forwarded_member_event_of(attributed, EventSelection::Launch)
}

/// [`forwarded_member_event`] for an event of the selection `selection`.
fn forwarded_member_event_of(
    attributed: AttributedEvent,
    selection: EventSelection,
) -> ForwardedMemberEvent {
    let compaction_rejection = compaction_rejection_alert(&attributed);
    let failed_run_pages = run_failure_pages(&attributed.envelope.payload);
    let envelope = attributed_event_to_unified(attributed);
    let alert = match compaction_rejection {
        Some(alert) => Some(alert),
        None if failed_run_pages => host_loop_crash_alert(&envelope),
        None => None,
    };
    ForwardedMemberEvent {
        envelope,
        alert,
        selection,
        mob_incarnation: None,
    }
}

/// Whether a member event is a run failure that pages as `HostLoopCrash`: a
/// `RunFailed` whose typed failure class is anything but `Cancelled`. A
/// cancelled run ended because it was asked to (an interrupt, a mob stop, a
/// shutdown cancelling in-flight work), not because the member's loop
/// failed; its `run_failed` event still reaches the console and event log.
fn run_failure_pages(payload: &AgentEvent) -> bool {
    matches!(
        payload,
        AgentEvent::RunFailed { error_report, .. }
            if error_report.class != meerkat_core::event::AgentErrorClass::Cancelled
    )
}

/// The `HostLoopCrash` alert for a failed member run, named by the event id
/// and member alias the console and event log key the run by, with the
/// failure the projected payload carries.
fn host_loop_crash_alert(envelope: &EventEnvelope<UnifiedEvent>) -> Option<ErrorEvent> {
    let UnifiedEvent::Agent {
        agent_id, payload, ..
    } = &envelope.event
    else {
        return None;
    };
    Some(ErrorEvent::HostLoopCrash {
        member_id: agent_id.clone(),
        error: lifecycle::run_failed_crash_error(&envelope.event_id, payload.as_ref()),
    })
}

/// Compaction persistence rejections must page rather than pass as ordinary
/// console traffic — meerkat emits `CompactionFailed` on every rejected
/// compaction commit, and fleets otherwise discover wedged members by
/// silence. Extracted here, where the member event and its session source
/// identity are still typed.
fn compaction_rejection_alert(attributed: &AttributedEvent) -> Option<ErrorEvent> {
    let AgentEvent::CompactionFailed { reason } = &attributed.envelope.payload else {
        return None;
    };
    // Live member session streams stamp session source identity; a
    // non-session source has no session to attribute.
    let session_id = attributed
        .envelope
        .source
        .session_id()
        .map(ToString::to_string)
        .unwrap_or_default();
    // The projection-handoff refusal carries the severity facts typed: the
    // preserved-history fit is the wedged-member (page) vs still-progressing
    // (log line) discriminator, and hosts must not fish it out of the message
    // string. Other compaction failure reasons have no fit verdict to carry.
    let (preserved_history, attempted_entries) = match reason {
        meerkat_core::event::CompactionFailureReason::ProjectionHandoffRefused {
            preserved_history,
            attempted_entries,
            ..
        } => (Some((*preserved_history).into()), Some(*attempted_entries)),
        _ => (None, None),
    };
    Some(ErrorEvent::CompactionPersistenceRejected {
        identity: crate::member_comms_id::runtime_event_alias(&attributed.source),
        session_id,
        error: reason.to_string(),
        preserved_history,
        attempted_entries,
    })
}

/// Identifies this process's member event streams. Meerkat numbers a
/// member's stream from the start again whenever the stream is recreated, so
/// sequence numbers only order events within one stream lifetime.
static SOURCE_EVENT_PROCESS_EPOCH: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| uuid::Uuid::new_v4().simple().to_string());

/// The stream lifetime `attributed.envelope.seq` belongs to: this process and
/// the member incarnation (generation and fence) that emitted it. Sequences
/// from different epochs are not comparable; consumers order them by arrival.
fn source_event_epoch(attributed: &AttributedEvent) -> String {
    format!(
        "{}.{}.{}",
        *SOURCE_EVENT_PROCESS_EPOCH,
        attributed.source.generation.get(),
        attributed.source_fence_token.get()
    )
}

fn attributed_event_to_unified(attributed: AttributedEvent) -> EventEnvelope<UnifiedEvent> {
    let mut payload =
        crate::mob_handle_runtime::console_agent_event_payload(&attributed.envelope.payload);
    if let Some(object) = payload.as_object_mut() {
        // The event publisher owns source scope, including replay from an older
        // session. Never substitute the member's current session at read time.
        if let Some(session_id) = attributed.envelope.source.session_id() {
            object.insert("session_id".to_string(), json!(session_id));
            object.insert(
                "source_sequence".to_string(),
                json!(attributed.envelope.seq),
            );
            object.insert(
                "source_epoch".to_string(),
                json!(source_event_epoch(&attributed)),
            );
        }
    }
    EventEnvelope {
        event_id: format!("evt-agent-{}", attributed.envelope.event_id),
        source: "agent".to_string(),
        timestamp_ms: attributed.envelope.timestamp_ms,
        event: UnifiedEvent::Agent {
            // The runtime id's member component is the comms-safe roster
            // encoding (meerkat 0.7 `MemberCommsName`); decode back to the
            // public alias space here so console replay resolution, the
            // `meta/events/subscribe` buffer, and the event log all key
            // events by the same ids that spawn/reserve paths register.
            agent_id: crate::member_comms_id::runtime_event_alias(&attributed.source),
            event_type: agent_event_type(&attributed.envelope.payload).to_string(),
            // Project through the console wire shape (not the raw 0.7 event)
            // so downstream surfaces — console timeline frames, the
            // `meta/events/subscribe` replay buffer, and the event-log
            // query — keep the `result`/`tool_call_id` keys the SDKs parse.
            payload: Some(payload),
        },
    }
}

/// A memory-event sink that files in `events`: the host's console events
/// for the launch mob's memory ([`UnifiedRuntime::memory_event_sink`]), a
/// hosted mob's own console events for that mob's memory. Must be called
/// from async context: the sink captures the current runtime handle.
pub(crate) fn console_memory_event_sink(
    events: ConsoleEventStore,
) -> Arc<dyn crate::memory::events::MemoryEventSink> {
    Arc::new(ConsoleMemoryEventSink {
        store: events,
        handle: tokio::runtime::Handle::current(),
    })
}

/// Projects [`crate::memory::events::MemoryTimelineEvent`]s onto the
/// console timeline. Sync fire-and-forget: the async append is spawned on
/// the captured runtime handle, so emitters inside mutexes or blocking
/// threads never wait on the event surface.
struct ConsoleMemoryEventSink {
    store: ConsoleEventStore,
    handle: tokio::runtime::Handle,
}

impl crate::memory::events::MemoryEventSink for ConsoleMemoryEventSink {
    fn emit(&self, event: crate::memory::events::MemoryTimelineEvent) {
        let store = self.store.clone();
        let identity = event.identity().map(str::to_string);
        let event_type = event.event_type().to_string();
        let mut data = event.data();
        // A member's memory event that names its session (`session_key`)
        // names it to the console too (`session_id`), so the console
        // witnesses the frame by that session's member.
        if identity.is_some()
            && let Some(object) = data.as_object_mut()
            && let Some(session) = object
                .get("session_key")
                .filter(|session| session.is_string())
                .cloned()
        {
            object.entry("session_id").or_insert(session);
        }
        self.handle.spawn(async move {
            match identity {
                // A member's memory event: the store refuses it under a
                // runtime-plane identity.
                Some(identity) => {
                    store.append(identity, None, event_type, data).await;
                }
                None => {
                    store.append_runtime_plane_event(event_type, data).await;
                }
            }
        });
    }
}

#[cfg(test)]
#[cfg(any(
    not(feature = "unit-split"),
    feature = "unit-part-1",
    feature = "unit-voice"
))]
#[allow(clippy::expect_used, clippy::panic)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;
    use meerkat_mob::ids::Generation;

    /// The identity plane of `handle`'s mob over `slot`, the slot a test
    /// attaches its identity runtime to.
    fn identity_plane_of(
        handle: &MobHandle,
        slot: &Arc<std::sync::RwLock<Option<Arc<crate::identity_first::IdentityRuntime>>>>,
    ) -> crate::mob_handle_runtime::MobIdentityPlane {
        crate::mob_handle_runtime::MobIdentityPlane::new(handle.mob_id().clone(), Arc::clone(slot))
    }

    /// The identity a test member's stream is keyed by, read from its
    /// label: the members these tests seat all carry it.
    fn durable_identity_label(labels: &BTreeMap<String, String>) -> Option<String> {
        crate::member_comms_id::durable_identity_label(labels).map(str::to_owned)
    }

    /// The memory sink keeps `_system` for identity-less memory events and
    /// never writes a member's memory event under a runtime-plane identity.
    #[tokio::test]
    async fn memory_sink_uses_runtime_plane_identity_only_for_identity_less_events() {
        use crate::memory::events::{MemoryEventSink as _, MemoryTimelineEvent};

        let store = ConsoleEventStore::new();
        let sink = ConsoleMemoryEventSink {
            store: store.clone(),
            handle: tokio::runtime::Handle::current(),
        };
        sink.emit(MemoryTimelineEvent::HarvestCompleted {
            realm: "realm".to_string(),
            identity: "__console__".to_string(),
            promoted: 1,
            tombstoned: 0,
        });
        sink.emit(MemoryTimelineEvent::DreamSkipped {
            realm: "realm".to_string(),
            reason: "idle".to_string(),
        });
        // The sink appends on spawned tasks, in emit order on this runtime.
        let replay = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let replay = store.replay_all(None).await.expect("replay");
                if replay
                    .iter()
                    .any(|event| event.event_type == "memory.dream.skipped")
                {
                    return replay;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the identity-less memory event lands");
        assert!(
            replay
                .iter()
                .any(|event| event.event_type == "memory.dream.skipped"
                    && event.identity == "_system"),
            "an identity-less memory event keeps the system identity"
        );
        assert!(
            !replay.iter().any(|event| event.identity == "__console__"),
            "a member memory event never lands under a runtime-plane identity"
        );
    }

    /// Console attribution of a member named with a runtime-plane identity:
    /// its agent events are refused whatever spelling its roster id uses.
    #[tokio::test]
    async fn agent_events_of_runtime_plane_roster_ids_are_refused() {
        let store = ConsoleEventStore::new();
        for (index, member_id) in ["_system", "__console__", "mk--__system", "mk--rt_c__system"]
            .into_iter()
            .enumerate()
        {
            let mut attributed = attributed_text_delta(member_id, 1);
            attributed.envelope.event_id = uuid::Uuid::from_u128(index as u128 + 1);
            store
                .project_unified_event(&attributed_event_to_unified(attributed))
                .await;
        }
        let replay = store.replay_all(None).await.expect("replay");
        assert!(
            replay
                .iter()
                .all(|event| event.event_type == "runtime_bootstrapped"
                    || (event.identity != "_system" && event.identity != "__console__")),
            "no member event lands under a runtime-plane identity: {replay:#?}"
        );
    }

    fn attributed_text_delta(member_id: &str, generation: u64) -> AttributedEvent {
        AttributedEvent {
            source: AgentRuntimeId::new(
                AgentIdentity::from(member_id),
                Generation::new(generation),
            ),
            source_fence_token: FenceToken::new(1),
            role: ProfileName::from("worker"),
            envelope: meerkat_core::event::EventEnvelope {
                event_id: Default::default(),
                source: meerkat_core::event::EventSourceIdentity::runtime("test"),
                seq: 0,
                mob_id: None,
                timestamp_ms: 1,
                payload: AgentEvent::TextDelta {
                    assistant_message_id: None,
                    delta: "hello".to_string(),
                },
            },
        }
    }

    #[test]
    fn attributed_projection_preserves_exact_source_session_and_sequence() {
        let session_id = meerkat_core::SessionId::new();
        let mut attributed = attributed_text_delta("router", 1);
        attributed.envelope.source =
            meerkat_core::event::EventSourceIdentity::session(session_id.clone());
        attributed.envelope.seq = 41;
        let projected = attributed_event_to_unified(attributed);
        let UnifiedEvent::Agent {
            payload: Some(payload),
            ..
        } = projected.event
        else {
            panic!("expected agent payload");
        };
        assert_eq!(payload["session_id"], json!(session_id));
        assert_eq!(payload["source_sequence"], json!(41));
        assert_eq!(payload["delta"], "hello");
        // The sequence is scoped to this process and member incarnation.
        let epoch = payload["source_epoch"].as_str().expect("source epoch");
        assert!(epoch.ends_with(".1.1"), "{epoch}");
        let mut respawned = attributed_text_delta("router", 2);
        respawned.envelope.source = meerkat_core::event::EventSourceIdentity::session(session_id);
        let UnifiedEvent::Agent {
            payload: Some(respawned),
            ..
        } = attributed_event_to_unified(respawned).event
        else {
            panic!("expected respawned agent payload");
        };
        assert_ne!(respawned["source_epoch"], payload["source_epoch"]);
        let legacy = attributed_event_to_unified(attributed_text_delta("router", 1));
        let UnifiedEvent::Agent {
            payload: Some(payload),
            ..
        } = legacy.event
        else {
            panic!("expected legacy agent payload");
        };
        assert!(payload.get("session_id").is_none());
        assert!(payload.get("source_sequence").is_none());
        assert!(payload.get("source_epoch").is_none());
    }

    #[test]
    fn identity_stream_tracking_uses_trusted_durable_identity_label() {
        let labels =
            BTreeMap::from([("agent_identity".to_string(), "review:singleton".to_string())]);
        assert_eq!(
            durable_identity_label(&labels).as_deref(),
            Some("review:singleton")
        );
        assert_eq!(
            durable_identity_label(&BTreeMap::new()),
            None,
            "ordinary mobs must not be guessed into identity authority"
        );
    }

    /// Regression: identity-first members spawn under comms-safe encoded
    /// roster ids (`mk--…`); the agent-event ingest must decode the member
    /// component back to the public alias space before console/SDK
    /// projection, or events project under junk identities and reserved
    /// interactions never complete.
    #[test]
    fn attributed_event_ingest_decodes_encoded_roster_member_ids() {
        let encoded = crate::member_comms_id::mob_member_id_str("rt:review:singleton:0");
        assert!(encoded.starts_with("mk--"), "precondition: alias encodes");
        let unified = attributed_event_to_unified(attributed_text_delta(&encoded, 1));
        let UnifiedEvent::Agent { agent_id, .. } = unified.event else {
            panic!("expected agent event");
        };
        assert_eq!(agent_id, "rt:review:singleton:0:1");
    }

    #[test]
    fn attributed_event_ingest_passes_plain_member_ids_through() {
        let unified = attributed_event_to_unified(attributed_text_delta("worker-one", 0));
        let UnifiedEvent::Agent { agent_id, .. } = unified.event else {
            panic!("expected agent event");
        };
        assert_eq!(agent_id, "worker-one:0");
    }

    /// The console drops an agent event by its Core event id, never by its
    /// content. Two Core events with the same member, payload, sequence and
    /// timestamp still carry distinct UUIDv7 ids, so both are kept; only a
    /// redelivered copy of one of them (the same id) is dropped.
    #[tokio::test]
    async fn console_projection_keeps_identical_events_and_drops_a_redelivered_copy() {
        let core_event = || {
            let mut envelope = meerkat_core::event::EventEnvelope::new_with_source(
                meerkat_core::event::EventSourceIdentity::runtime("test"),
                7,
                None,
                AgentEvent::TextDelta {
                    assistant_message_id: None,
                    delta: "same words".to_string(),
                },
            );
            envelope.timestamp_ms = 1;
            let mut attributed = attributed_text_delta("worker-one", 0);
            attributed.envelope = envelope;
            attributed
        };
        let first = core_event();
        let second = core_event();
        assert_ne!(
            first.envelope.event_id, second.envelope.event_id,
            "Core mints a fresh id for every event"
        );
        assert_eq!(
            serde_json::to_value(&first.envelope.payload).expect("payload serializes"),
            serde_json::to_value(&second.envelope.payload).expect("payload serializes")
        );
        assert_eq!(first.envelope.seq, second.envelope.seq);

        let store = console_events::ConsoleEventStore::new();
        store
            .register_runtime_identity("worker-one:0", "worker-one")
            .await;
        let first_id = format!("evt-agent-{}", first.envelope.event_id);
        let second_id = format!("evt-agent-{}", second.envelope.event_id);
        store
            .project_unified_event(&attributed_event_to_unified(first.clone()))
            .await;
        store
            .project_unified_event(&attributed_event_to_unified(second))
            .await;
        // The same Core event delivered again.
        store
            .project_unified_event(&attributed_event_to_unified(first))
            .await;

        let replay = store
            .replay_all(None)
            .await
            .expect("all-events replay should succeed");
        // Registration records its own console event; keep the agent events.
        let agent_events = replay
            .iter()
            .filter(|event| event.event_id.starts_with("evt-agent-"))
            .collect::<Vec<_>>();
        let ids = agent_events
            .iter()
            .map(|event| event.event_id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, vec![first_id.as_str(), second_id.as_str()]);
        assert_eq!(agent_events[0].data, agent_events[1].data);
    }

    /// Regression: the callers' outer `select!` drops and recreates the
    /// `wait()` future on every forwarded member event, so a safety deadline
    /// computed inside `wait` would reset under sustained event traffic and
    /// the safety reconcile would never fire. The deadline must persist in
    /// the cadence and eventually complete a recreated `wait`.
    #[tokio::test(start_paused = true)]
    async fn reconcile_cadence_safety_deadline_survives_recreated_waits() {
        let mut cadence = ReconcileCadence::new(&None);
        let mut fired = false;
        // Seven 5s rounds = 35s of simulated event churn; the 30s deadline
        // anchored at construction must fire within them.
        for _ in 0..7 {
            tokio::select! {
                () = cadence.wait(None) => {
                    fired = true;
                    break;
                }
                () = tokio::time::sleep(Duration::from_secs(5)) => {}
            }
        }
        assert!(
            fired,
            "safety reconcile starved: recreated wait futures reset the deadline"
        );
    }

    /// The safety bound is "at most 30s since the last reconcile pass", not
    /// "since construction": `rebind` (which ends every reconcile pass) must
    /// re-arm the deadline.
    #[tokio::test(start_paused = true)]
    async fn reconcile_cadence_rebind_rearms_safety_deadline() {
        let mut cadence = ReconcileCadence::new(&None);
        tokio::time::sleep(Duration::from_secs(20)).await;
        cadence.rebind(&[]);
        tokio::select! {
            () = cadence.wait(None) => {
                panic!("deadline fired 30s after construction despite rebind re-arm")
            }
            () = tokio::time::sleep(Duration::from_secs(29)) => {}
        }
        tokio::select! {
            () = cadence.wait(None) => {}
            () = tokio::time::sleep(Duration::from_secs(2)) => {
                panic!("re-armed deadline did not fire 30s after rebind")
            }
        }
    }

    /// A pass that starts a mob's machine watcher is followed by another at
    /// once: the watcher sees only the changes after it was made, so a
    /// member that went live while that pass ran (a boot wake, a run resumed
    /// at boot) is read by the next pass instead of waiting for the safety
    /// tick. The rebind that starts the watcher sets the safety deadline to
    /// now, and the wait that follows returns at once. RED on the base: every
    /// rebind armed now + 30 s. (The wait alone does not tell the two apart:
    /// a watcher cloned from the handle's receiver may already hold an unseen
    /// change.)
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_pass_that_starts_a_watcher_is_followed_by_another_at_once() {
        let runtime =
            super::lifecycle::stop_degrade_tests::empty_runtime("console-first-watch").await;
        let handle = runtime.mob_handle();
        let mut cadence = ReconcileCadence::new(&None);
        cadence.rebind(std::slice::from_ref(&handle));
        assert!(
            cadence.next_safety_deadline <= tokio::time::Instant::now(),
            "the rebind that started a watcher schedules the next pass now"
        );
        tokio::time::timeout(Duration::from_secs(5), cadence.wait(None))
            .await
            .expect("the pass that started the watcher is followed by another at once");
        cadence.rebind(std::slice::from_ref(&handle));
        assert!(
            cadence.next_safety_deadline > tokio::time::Instant::now(),
            "a rebind that starts no watcher keeps the safety interval"
        );
        runtime.shutdown().await;
    }

    /// Regression: the console forwarder must only hold a live subscription
    /// for Active members. A Retiring member can keep stale binding atoms
    /// while its session injector is gone, so subscribing it fails every
    /// 250ms reconcile tick — the 4×/s "failed to subscribe" hot-loop
    /// (observed ~49k warnings over 3.4h on one wedged-retiring alias).
    #[test]
    fn forwarder_only_subscribes_active_members() {
        assert!(forwarder_should_subscribe(MobMemberStatus::Active));
        assert!(!forwarder_should_subscribe(MobMemberStatus::Retiring));
        assert!(!forwarder_should_subscribe(MobMemberStatus::Broken));
        assert!(!forwarder_should_subscribe(MobMemberStatus::Completed));
        assert!(!forwarder_should_subscribe(MobMemberStatus::Unknown));
    }

    /// The backoff for a persistently-failing Active subscribe must grow from
    /// one reconcile tick and cap, so even a genuinely stuck member retries at
    /// most ~once per cap instead of 4×/s.
    #[test]
    fn subscribe_backoff_grows_and_caps() {
        const { assert!(PERMANENT_STREAM_FAILURE_THRESHOLD > 1) };
        assert_eq!(subscribe_backoff_delay(0), SUBSCRIBE_BACKOFF_BASE);
        assert_eq!(subscribe_backoff_delay(1), SUBSCRIBE_BACKOFF_BASE * 2);
        assert_eq!(subscribe_backoff_delay(3), SUBSCRIBE_BACKOFF_BASE * 8);
        assert_eq!(subscribe_backoff_delay(7), SUBSCRIBE_BACKOFF_MAX);
        // Saturates at the cap for arbitrarily many failures (no shift overflow).
        assert_eq!(subscribe_backoff_delay(50), SUBSCRIBE_BACKOFF_MAX);
        assert!(subscribe_backoff_delay(2) > subscribe_backoff_delay(1));
    }

    async fn bootstrap_minimal_runtime(temp_dir: &tempfile::TempDir) -> UnifiedRuntime {
        let session_path = temp_dir.path().join("sessions");
        std::fs::create_dir_all(&session_path).expect("session path");
        let factory = meerkat::AgentFactory::new(&session_path);
        let session_service: Arc<dyn meerkat_mob::MobSessionService> = Arc::new(
            meerkat::build_ephemeral_service(factory, meerkat::Config::default(), 16),
        );

        // A mob id per call: it names process-wide comms participants, and
        // the suite runs the tests that bootstrap this runtime concurrently.
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"alert-mob-{}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n",
            uuid::Uuid::new_v4().simple()
        ))
        .expect("parse mob definition");
        let mob_spec = MobBootstrapSpec::new(
            definition,
            meerkat_mob::MobStorage::in_memory(),
            session_service,
        )
        .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(meerkat_client::TestClient::for_provider(
                meerkat_core::Provider::OpenAI,
            ))),
        });
        let module_config = MetaConfig {
            modules: vec![],
            discovery: crate::types::DiscoverySpec {
                namespace: "compaction-alert".to_string(),
                modules: vec![],
            },
            pre_spawn: vec![],
        };
        UnifiedRuntime::bootstrap(mob_spec, module_config, Duration::from_secs(2))
            .await
            .expect("bootstrap unified runtime")
    }

    /// Push member `CompactionFailed` events carrying `reasons` through the
    /// real drain path and return the alerts the error hook received.
    ///
    /// Every reason rides ONE bootstrapped runtime. The mapping is only worth
    /// anything if the fields survive the forwarder, the drain, and the
    /// detached hook fire, so this goes the whole way to the hook — but the
    /// lib suite runs ~1500 tests in one process and `bootstrap`'s 2s budget
    /// is a wall-clock allowance, so a second concurrent bootstrap is load
    /// the suite should not have to carry.
    async fn compaction_alerts_through_drain(
        session_id: &meerkat_core::types::SessionId,
        reasons: Vec<meerkat_core::event::CompactionFailureReason>,
    ) -> Vec<ErrorEvent> {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let mut runtime = bootstrap_minimal_runtime(&temp_dir).await;

        let captured: Arc<tokio::sync::Mutex<Vec<ErrorEvent>>> =
            Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let hook_captured = captured.clone();
        let hook: ErrorHook = Arc::new(move |event| {
            let hook_captured = hook_captured.clone();
            Box::pin(async move {
                hook_captured.lock().await.push(event);
            })
        });
        runtime.set_error_hook(hook);

        let event_tx = runtime.install_test_event_ingress().await;
        let expected = reasons.len();
        for (seq, reason) in reasons.into_iter().enumerate() {
            let attributed = AttributedEvent {
                source: AgentRuntimeId::new(
                    AgentIdentity::from("compaction-worker"),
                    Generation::new(0),
                ),
                source_fence_token: FenceToken::new(1),
                role: ProfileName::from("worker"),
                envelope: meerkat_core::event::EventEnvelope {
                    event_id: Default::default(),
                    source: meerkat_core::event::EventSourceIdentity::session(session_id.clone()),
                    seq: seq as u64,
                    mob_id: None,
                    timestamp_ms: 9,
                    payload: AgentEvent::CompactionFailed { reason },
                },
            };
            event_tx
                .send(forwarded_member_event(attributed))
                .await
                .expect("send forwarded event");
        }
        runtime
            .drain_mob_agent_events()
            .await
            .expect("drain member events");

        // `fire_error` spawns a detached task; wait bounded for every hook.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            if captured.lock().await.len() >= expected {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "error hook did not receive all {expected} compaction persistence rejections"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let alerts = captured.lock().await.clone();
        runtime.shutdown().await;
        alerts
    }

    /// Compaction persistence rejections must page, not pass as ordinary
    /// console traffic: member `CompactionFailed` agent events pushed through
    /// the drain path fire the error hook with the typed
    /// `CompactionPersistenceRejected` alert carrying the member identity,
    /// the emitting session, and the rejection detail.
    ///
    /// meerkat's typed `ProjectionHandoffRefused` reason additionally lands
    /// its severity facts on the hook typed: the preserved-history fit
    /// discriminator (page vs log line) and the attempted entry count arrive
    /// as fields, not as message substrings, while `error` keeps the full
    /// human rendering for catch-all adopters. `StillFits` is the
    /// discriminating value — an "always page" default would say
    /// `OverWindow`. Every other failure reason carries no verdict at all.
    #[tokio::test]
    async fn compaction_failures_page_error_hook_with_typed_fit_through_drain() {
        let session_id = meerkat_core::types::SessionId::new();
        let alerts = compaction_alerts_through_drain(
            &session_id,
            vec![
                meerkat_core::event::CompactionFailureReason::TranscriptRewriteFailed {
                    message: "runtime epoch mismatch".to_string(),
                },
                meerkat_core::event::CompactionFailureReason::ProjectionHandoffRefused {
                    refusal: meerkat_core::memory::CompactionHandoffRefusal::RuntimeEpochRotated,
                    preserved_history:
                        meerkat_core::event::CompactionPreservedHistoryFit::StillFits,
                    attempted_entries: 12,
                    message: "runtime epoch rotated under the coordinator".to_string(),
                },
            ],
        )
        .await;

        // The hook fires from detached tasks, so arrival order is not the
        // send order: pick each alert out by the fact under test.
        let mut untyped = None;
        let mut typed = None;
        for alert in &alerts {
            match alert {
                ErrorEvent::CompactionPersistenceRejected {
                    identity,
                    session_id: rejected_session,
                    error,
                    preserved_history,
                    attempted_entries,
                } => {
                    assert_eq!(identity, "compaction-worker:0");
                    assert_eq!(rejected_session, &session_id.to_string());
                    if preserved_history.is_some() {
                        typed = Some((error.clone(), *preserved_history, *attempted_entries));
                    } else {
                        untyped = Some((error.clone(), *attempted_entries));
                    }
                }
                other => panic!("expected CompactionPersistenceRejected, got {other:?}"),
            }
        }

        let (untyped_error, untyped_entries) =
            untyped.unwrap_or_else(|| panic!("the non-handoff failure must page too: {alerts:?}"));
        assert!(
            untyped_error.contains("runtime epoch mismatch"),
            "error must carry the rejection detail: {untyped_error}"
        );
        assert_eq!(
            untyped_entries, None,
            "a non-handoff compaction failure carries no fit verdict"
        );

        let (typed_error, typed_fit, typed_entries) = typed.unwrap_or_else(|| {
            panic!("the projection-handoff refusal must page with its fit: {alerts:?}")
        });
        assert_eq!(
            typed_fit,
            Some(CompactionPreservedHistoryFit::StillFits),
            "the wedged/progressing discriminator must cross typed"
        );
        assert_eq!(typed_entries, Some(12));
        assert!(
            typed_error.contains("runtime epoch rotated under the coordinator"),
            "error must keep the human rendering: {typed_error}"
        );
    }

    /// Push one member `RunFailed` event per `(class, message)` through the
    /// real drain path and return the alerts the error hook received by the
    /// time the last event's alert arrived. `#[tokio::test]` runs one thread,
    /// so the detached hook tasks run in the order the drain fired them: once
    /// the last event's alert is in, every earlier one is in too.
    async fn run_failure_alerts_through_drain(
        failures: Vec<(meerkat_core::event::AgentErrorClass, &str)>,
    ) -> Vec<ErrorEvent> {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let mut runtime = bootstrap_minimal_runtime(&temp_dir).await;

        let captured: Arc<tokio::sync::Mutex<Vec<ErrorEvent>>> =
            Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let hook_captured = captured.clone();
        let hook: ErrorHook = Arc::new(move |event| {
            let hook_captured = hook_captured.clone();
            Box::pin(async move {
                hook_captured.lock().await.push(event);
            })
        });
        runtime.set_error_hook(hook);

        let event_tx = runtime.install_test_event_ingress().await;
        let session_id = meerkat_core::types::SessionId::new();
        let last_message = failures
            .last()
            .map(|(_, message)| (*message).to_string())
            .expect("at least one failed run");
        for (seq, (class, message)) in failures.into_iter().enumerate() {
            let attributed = AttributedEvent {
                source: AgentRuntimeId::new(AgentIdentity::from("run-worker"), Generation::new(0)),
                source_fence_token: FenceToken::new(1),
                role: ProfileName::from("worker"),
                envelope: meerkat_core::event::EventEnvelope {
                    event_id: Default::default(),
                    source: meerkat_core::event::EventSourceIdentity::session(session_id.clone()),
                    seq: seq as u64,
                    mob_id: None,
                    timestamp_ms: 9,
                    payload: AgentEvent::RunFailed {
                        session_id: session_id.clone(),
                        identity: Default::default(),
                        error_report: meerkat_core::event::AgentErrorReport {
                            class,
                            reason: None,
                            message: message.to_string(),
                        },
                        terminal_cause_kind: None,
                    },
                },
            };
            event_tx
                .send(forwarded_member_event(attributed))
                .await
                .expect("send forwarded event");
        }
        runtime
            .drain_mob_agent_events()
            .await
            .expect("drain member events");

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            let last_paged = captured.lock().await.iter().any(|alert| {
                matches!(
                    alert,
                    ErrorEvent::HostLoopCrash { error, .. } if error.contains(&last_message)
                )
            });
            if last_paged {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the last failed run did not page: {:?}",
                captured.lock().await
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let alerts = captured.lock().await.clone();
        runtime.shutdown().await;
        alerts
    }

    /// A cancelled member run is not a host loop crash: an interrupt, a stop
    /// or a shutdown cancels in-flight work on purpose. Only a run that
    /// failed pages `HostLoopCrash`, decided on the typed failure class.
    #[tokio::test]
    async fn a_cancelled_member_run_does_not_page_as_a_host_loop_crash() {
        use meerkat_core::event::AgentErrorClass;

        let alerts = run_failure_alerts_through_drain(vec![
            (AgentErrorClass::Cancelled, "Run was cancelled"),
            (
                AgentErrorClass::Llm,
                "LLM error: authentication failed (401)",
            ),
        ])
        .await;

        let crashes: Vec<(&str, &str)> = alerts
            .iter()
            .filter_map(|alert| match alert {
                ErrorEvent::HostLoopCrash { member_id, error } => {
                    Some((member_id.as_str(), error.as_str()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(crashes.len(), 1, "only the failed run pages: {alerts:?}");
        let (member_id, error) = crashes[0];
        assert_eq!(member_id, "run-worker:0");
        assert!(
            error.starts_with("agent run failed (event_id: evt-agent-")
                && error.ends_with("class=llm: LLM error: authentication failed (401)"),
            "the alert keeps its detail: {error}"
        );
    }

    /// Captures formatted tracing output so the default-sink tests can assert
    /// on the emitted records. `with_default` is thread-local, so everything
    /// asserted here must be logged synchronously on the calling thread.
    #[derive(Clone, Default)]
    struct CaptureWriter(Arc<std::sync::Mutex<Vec<u8>>>);

    impl CaptureWriter {
        fn contents(&self) -> String {
            String::from_utf8_lossy(
                &self
                    .0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner),
            )
            .into_owned()
        }
    }

    impl std::io::Write for CaptureWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for CaptureWriter {
        type Writer = CaptureWriter;

        fn make_writer(&'a self) -> Self::Writer {
            self.clone()
        }
    }

    pub(super) fn capture_tracing<T>(body: impl FnOnce() -> T) -> (T, String) {
        let writer = CaptureWriter::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(writer.clone())
            // INFO rather than WARN because the default sink deliberately
            // drops the resolution variant to INFO, and a test that capped at
            // WARN could not tell "logged at INFO" from "not logged at all".
            .with_max_level(tracing::Level::INFO)
            // Without this the formatter wraps every field name and `=` in
            // ANSI escapes, so `contains("hook_registered=false")` reads a
            // string that is never literally present.
            .with_ansi(false)
            .finish();
        // A second registered Dispatch keeps callsite interest from being
        // cached `never` by threads without a subscriber.
        let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        let value = tracing::subscriber::with_default(subscriber, body);
        (value, writer.contents())
    }

    fn sample_alert() -> ErrorEvent {
        ErrorEvent::CompactionPersistenceRejected {
            identity: "compaction-worker:0".to_string(),
            session_id: "sess-1".to_string(),
            error: "runtime refused the durable compaction projection handoff".to_string(),
            preserved_history: Some(CompactionPreservedHistoryFit::OverWindow),
            attempted_entries: Some(12),
        }
    }

    /// An `ErrorEvent` fired with NO hook registered must still reach the log,
    /// with its typed variant and fields — a paging channel that discards when
    /// nobody wired it is indistinguishable from a healthy fleet. Fired
    /// through `fire_error_hook` (not the log helper directly) so the test
    /// covers the branch that used to drop the event on the floor.
    #[test]
    fn error_event_without_hook_still_reaches_the_log() {
        let slot: SharedErrorHook = Arc::new(std::sync::RwLock::new(None));
        // No hook means no `tokio::spawn`, so this needs no runtime — which is
        // also what keeps the record on this thread where the capture sees it.
        let ((), logged) = capture_tracing(|| fire_error_hook(&slot, sample_alert()));

        assert!(
            logged.contains("CompactionPersistenceRejected"),
            "the typed variant must be named in the record: {logged}"
        );
        assert!(
            logged.contains("OverWindow") && logged.contains("compaction-worker:0"),
            "typed fields must ride the record, not just the Display string: {logged}"
        );
        assert!(
            logged.contains("hook_registered=false"),
            "the record must say nobody was listening: {logged}"
        );
    }

    /// A wired host loses nothing: the record is still emitted, marked as
    /// delivered. Split from the delivery assertion below so that a single
    /// mutation of either behaviour fails its own test.
    #[test]
    fn error_event_with_hook_is_logged_as_delivered() {
        let hook: ErrorHook = Arc::new(move |_event| Box::pin(async move {}));
        let slot: SharedErrorHook = Arc::new(std::sync::RwLock::new(Some(hook)));

        // The dispatch spawns, so this needs a runtime; the log record itself
        // is still written synchronously on this thread.
        let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
        let _guard = runtime.enter();
        let ((), logged) = capture_tracing(|| fire_error_hook(&slot, sample_alert()));

        assert!(
            logged.contains("hook_registered=true"),
            "a wired host still gets the record, marked as delivered: {logged}"
        );
    }

    /// The default sink is an addition to the hook, not a second delivery
    /// path through it: a registered hook must fire EXACTLY once per event.
    #[tokio::test]
    async fn registered_error_hook_fires_exactly_once() {
        let captured: Arc<tokio::sync::Mutex<Vec<ErrorEvent>>> =
            Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let hook_captured = captured.clone();
        let hook: ErrorHook = Arc::new(move |event| {
            let hook_captured = hook_captured.clone();
            Box::pin(async move {
                hook_captured.lock().await.push(event);
            })
        });
        let slot: SharedErrorHook = Arc::new(std::sync::RwLock::new(Some(hook)));

        fire_error_hook(&slot, sample_alert());

        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            if !captured.lock().await.is_empty() {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "registered hook never received the event"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // Settle any second delivery a double-dispatch bug would produce.
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            captured.lock().await.len(),
            1,
            "the hook must fire exactly once per event"
        );
    }

    /// The unwired notice must name the condition AND the fix. This is the
    /// same function `UnifiedRuntimeBuilder::build` calls when a host never
    /// registered a hook, so the text is pinned in one place.
    #[test]
    fn error_hook_absent_notice_points_at_the_registration_call() {
        let ((), logged) = capture_tracing(emit_error_hook_absent_notice);

        assert!(
            logged.contains("no error hook is registered"),
            "the notice must state the condition plainly: {logged}"
        );
        assert!(
            logged.contains("on_error"),
            "the notice must point at the registration call: {logged}"
        );
    }

    /// The additive fields must not move the wire shape under an adopter
    /// that predates them: a rejection with no fit verdict serializes
    /// without the new keys, and a payload written before the fields
    /// existed still deserializes.
    #[test]
    fn compaction_rejection_wire_shape_stays_additive() {
        let legacy_json = serde_json::json!({
            "category": "compaction_persistence_rejected",
            "identity": "compaction-worker:0",
            "session_id": "sess-1",
            "error": "compaction curator failed: no summary",
        });

        let alert: ErrorEvent =
            serde_json::from_value(legacy_json.clone()).expect("pre-field payload must load");
        assert_eq!(
            alert,
            ErrorEvent::CompactionPersistenceRejected {
                identity: "compaction-worker:0".to_string(),
                session_id: "sess-1".to_string(),
                error: "compaction curator failed: no summary".to_string(),
                preserved_history: None,
                attempted_entries: None,
            }
        );
        assert_eq!(
            serde_json::to_value(&alert).expect("serialize"),
            legacy_json,
            "an alert with no fit verdict must not emit the new keys"
        );

        let typed = ErrorEvent::CompactionPersistenceRejected {
            identity: "compaction-worker:0".to_string(),
            session_id: "sess-1".to_string(),
            error: "runtime refused the durable compaction projection handoff".to_string(),
            preserved_history: Some(CompactionPreservedHistoryFit::OverWindow),
            attempted_entries: Some(12),
        };
        let encoded = serde_json::to_value(&typed).expect("serialize typed");
        assert_eq!(
            encoded["preserved_history"],
            serde_json::json!("over_window")
        );
        assert_eq!(encoded["attempted_entries"], serde_json::json!(12));
        assert_eq!(
            serde_json::from_value::<ErrorEvent>(encoded).expect("round trip"),
            typed
        );
    }

    fn capturing_error_hook_slot() -> (SharedErrorHook, Arc<tokio::sync::Mutex<Vec<ErrorEvent>>>) {
        let captured: Arc<tokio::sync::Mutex<Vec<ErrorEvent>>> =
            Arc::new(tokio::sync::Mutex::new(Vec::new()));
        let hook_captured = captured.clone();
        let hook: ErrorHook = Arc::new(move |event| {
            let hook_captured = hook_captured.clone();
            Box::pin(async move {
                hook_captured.lock().await.push(event);
            })
        });
        let slot: SharedErrorHook = Arc::new(std::sync::RwLock::new(Some(hook)));
        (slot, captured)
    }

    /// A probe round trip that goes unanswered past its budget must page
    /// `ActorLoopStalled` through the error hook with the waited budget.
    #[tokio::test(start_paused = true)]
    async fn stalled_actor_loop_pages_error_hook() {
        let (slot, captured) = capturing_error_hook_slot();
        let probe_task = tokio::spawn(run_actor_loop_probe(
            std::future::pending::<Result<MobState, MobError>>,
            slot,
            crate::actor_loop_health::ActorLoopHealth::shared(),
            Duration::from_mins(1),
            Duration::from_secs(30),
        ));

        // One interval (60s) + one budget (30s), plus slack for the
        // detached hook task.
        tokio::time::sleep(Duration::from_secs(95)).await;
        tokio::task::yield_now().await;

        let events = captured.lock().await;
        assert_eq!(events.len(), 1, "exactly one stall page: {events:?}");
        match &events[0] {
            ErrorEvent::ActorLoopStalled {
                probe_waited_secs,
                detail,
                stall_id,
                prior_resolved_stalls,
            } => {
                assert_eq!(*probe_waited_secs, 30);
                assert!(
                    detail.contains("QueryPhase"),
                    "detail must name the probe round trip: {detail}"
                );
                // A human reading this page must not conclude "it stopped
                // complaining, so it recovered" — the probe pages once per
                // stall by design, so only the correlated resolution can
                // close it.
                assert!(
                    detail.contains("PAGES ONCE") && detail.contains("silence is NOT recovery"),
                    "detail must say the absence of further pages is not recovery: {detail}"
                );
                assert!(
                    detail.contains("actor_loop_recovered") && detail.contains("stall_id 1"),
                    "detail must name the resolution to wait for, by id: {detail}"
                );
                assert_eq!(
                    *stall_id,
                    Some(1),
                    "the stall must carry the id its resolution will echo"
                );
                assert_eq!(*prior_resolved_stalls, Some(0));
            }
            other => panic!("expected ActorLoopStalled, got {other:?}"),
        }
        drop(events);
        probe_task.abort();
    }

    /// The wedged case, and the reason no counter can name it: the probe
    /// parks on the SAME round trip, so a loop that never answers pages
    /// exactly once and then goes silent — `prior_resolved_stalls` cannot
    /// climb, and "wedged" is the ABSENCE of a resolution on the receiver's
    /// clock. This pins the direction so a future change cannot quietly turn
    /// the count into a wedged proxy.
    #[tokio::test(start_paused = true)]
    async fn wedged_actor_loop_pages_once_and_never_resolves() {
        let (slot, captured) = capturing_error_hook_slot();
        let probe_task = tokio::spawn(run_actor_loop_probe(
            std::future::pending::<Result<MobState, MobError>>,
            slot,
            crate::actor_loop_health::ActorLoopHealth::shared(),
            Duration::from_mins(1),
            Duration::from_secs(30),
        ));

        // Long enough for several more probe cycles had any been possible.
        tokio::time::sleep(Duration::from_mins(10)).await;
        tokio::task::yield_now().await;

        let events = captured.lock().await;
        assert_eq!(
            events.len(),
            1,
            "a wedged loop pages once and cannot page again: {events:?}"
        );
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ErrorEvent::ActorLoopRecovered { .. })),
            "a wedged loop must never emit a resolution: {events:?}"
        );
        drop(events);
        probe_task.abort();
    }

    /// A stall that later drains must emit a resolution the receiver can
    /// PAIR with the incident it opened. The correlation is the point: an
    /// unpaired "something recovered" cannot close a specific incident, so
    /// the assertion is on matching ids, not merely on both events firing.
    #[tokio::test(start_paused = true)]
    async fn resolved_stall_emits_recovery_correlated_by_stall_id() {
        let (slot, captured) = capturing_error_hook_slot();
        // Answers after 50s: past the 30s budget, so it stalls, then drains.
        let probe_task = tokio::spawn(run_actor_loop_probe(
            || async {
                tokio::time::sleep(Duration::from_secs(50)).await;
                Ok(MobState::Running)
            },
            slot,
            crate::actor_loop_health::ActorLoopHealth::shared(),
            Duration::from_mins(1),
            Duration::from_secs(30),
        ));

        // One interval (60s) + the 50s answer, plus slack for the hook task.
        tokio::time::sleep(Duration::from_mins(2)).await;
        tokio::task::yield_now().await;

        let events = captured.lock().await;
        let stall_id = events
            .iter()
            .find_map(|event| match event {
                ErrorEvent::ActorLoopStalled { stall_id, .. } => Some(*stall_id),
                _ => None,
            })
            .unwrap_or_else(|| panic!("expected a stall page: {events:?}"));
        let (recovered_id, stalled_for_secs) = events
            .iter()
            .find_map(|event| match event {
                ErrorEvent::ActorLoopRecovered {
                    stall_id,
                    stalled_for_secs,
                } => Some((*stall_id, *stalled_for_secs)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("expected a resolution: {events:?}"));

        assert_eq!(
            Some(recovered_id),
            stall_id,
            "the resolution must name the stall it closes, or a receiver \
             cannot close the incident it opened: {events:?}"
        );
        assert!(
            stalled_for_secs >= 50,
            "the resolution must carry how long the loop was stalled, got \
             {stalled_for_secs}s"
        );
        drop(events);
        probe_task.abort();
    }

    /// The resolution is the one variant that reports a failure ending, so
    /// the default sink must not log it at ERROR — a recovery rendered as an
    /// error is a lie about severity and doubles the scary lines per stall.
    #[test]
    fn resolved_stall_is_not_logged_as_an_error() {
        let recovered = ErrorEvent::ActorLoopRecovered {
            stall_id: 7,
            stalled_for_secs: 42,
        };
        let ((), logged) = capture_tracing(|| log_error_event(&recovered, true));

        assert!(
            logged.contains("INFO"),
            "a resolution must log at INFO: {logged}"
        );
        assert!(
            !logged.contains("ERROR"),
            "a resolution must not log at ERROR: {logged}"
        );
        assert!(
            logged.contains("actor_loop_recovered") && logged.contains("42"),
            "the record must still carry the resolution facts: {logged}"
        );
    }

    /// Additivity: an `ActorLoopStalled` payload written before the
    /// correlation fields existed must still load, and a stall carrying them
    /// must round-trip. The operator deployment pages on this enum today.
    #[test]
    fn actor_loop_stall_wire_shape_stays_additive() {
        let legacy_json = serde_json::json!({
            "category": "actor_loop_stalled",
            "probe_waited_secs": 30,
            "detail": "QueryPhase probe round trip unanswered",
        });

        let alert: ErrorEvent =
            serde_json::from_value(legacy_json.clone()).expect("pre-field payload must load");
        assert_eq!(
            alert,
            ErrorEvent::ActorLoopStalled {
                probe_waited_secs: 30,
                detail: "QueryPhase probe round trip unanswered".to_string(),
                stall_id: None,
                prior_resolved_stalls: None,
            }
        );
        assert_eq!(
            serde_json::to_value(&alert).expect("serialize"),
            legacy_json,
            "a stall with no correlation must not emit the new keys"
        );

        let correlated = ErrorEvent::ActorLoopStalled {
            probe_waited_secs: 30,
            detail: "stalled".to_string(),
            stall_id: Some(3),
            prior_resolved_stalls: Some(2),
        };
        let encoded = serde_json::to_value(&correlated).expect("serialize correlated");
        assert_eq!(encoded["stall_id"], serde_json::json!(3));
        assert_eq!(
            serde_json::from_value::<ErrorEvent>(encoded).expect("round trip"),
            correlated
        );
    }

    /// A responsive command loop must never page across many probe cycles.
    #[tokio::test(start_paused = true)]
    async fn healthy_actor_loop_never_pages() {
        let (slot, captured) = capturing_error_hook_slot();
        let probes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = probes.clone();
        let probe_task = tokio::spawn(run_actor_loop_probe(
            move || {
                counted.fetch_add(1, Ordering::SeqCst);
                std::future::ready(Ok(MobState::Running))
            },
            slot,
            crate::actor_loop_health::ActorLoopHealth::shared(),
            Duration::from_mins(1),
            Duration::from_secs(30),
        ));

        tokio::time::sleep(Duration::from_secs(60 * 5 + 5)).await;
        tokio::task::yield_now().await;

        assert!(
            probes.load(Ordering::SeqCst) >= 4,
            "probe must keep its cadence on a healthy loop: {}",
            probes.load(Ordering::SeqCst)
        );
        assert!(
            captured.lock().await.is_empty(),
            "a healthy loop must not page"
        );
        probe_task.abort();
    }

    /// A stalled probe must never stack another round trip onto the blocked
    /// actor: one page, one parked command, no matter how many cycles pass.
    /// When the parked round trip finally drains, the cadence resumes and
    /// recovery does not page.
    #[tokio::test(start_paused = true)]
    async fn stalled_probe_never_stacks_and_resumes_after_recovery() {
        let (slot, captured) = capturing_error_hook_slot();
        let probes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let released = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let gate = Arc::new(tokio::sync::Notify::new());
        let counted = probes.clone();
        let released_probe = released.clone();
        let gate_probe = gate.clone();
        let probe_task = tokio::spawn(run_actor_loop_probe(
            move || {
                counted.fetch_add(1, Ordering::SeqCst);
                let released = released_probe.clone();
                let gate = gate_probe.clone();
                async move {
                    if !released.load(Ordering::SeqCst) {
                        gate.notified().await;
                    }
                    Ok(MobState::Running)
                }
            },
            slot,
            crate::actor_loop_health::ActorLoopHealth::shared(),
            Duration::from_mins(1),
            Duration::from_secs(30),
        ));

        // Many full interval+budget cycles while the first round trip is
        // parked: no second probe, no second page.
        tokio::time::sleep(Duration::from_mins(10)).await;
        tokio::task::yield_now().await;
        assert_eq!(
            probes.load(Ordering::SeqCst),
            1,
            "a stalled probe must not stack another round trip"
        );
        assert_eq!(
            captured.lock().await.len(),
            1,
            "a persisting stall pages exactly once"
        );

        // Drain the parked round trip; the probe resumes its cadence.
        released.store(true, Ordering::SeqCst);
        gate.notify_one();
        tokio::time::sleep(Duration::from_secs(61)).await;
        tokio::task::yield_now().await;
        assert!(
            probes.load(Ordering::SeqCst) >= 2,
            "probe must resume after the stalled round trip drains: {}",
            probes.load(Ordering::SeqCst)
        );
        // Recovery used to be an info log only. It is now an event, because a
        // receiver that can open an incident but never close it can only
        // escalate — so the drained round trip must produce exactly one
        // resolution, correlated to the stall it closes.
        let events = captured.lock().await;
        assert_eq!(
            events.len(),
            2,
            "the drained stall must produce its resolution: {events:?}"
        );
        let stall_id = match &events[0] {
            ErrorEvent::ActorLoopStalled { stall_id, .. } => *stall_id,
            other => panic!("expected the stall first, got {other:?}"),
        };
        match &events[1] {
            ErrorEvent::ActorLoopRecovered {
                stall_id: closed, ..
            } => {
                assert_eq!(
                    Some(*closed),
                    stall_id,
                    "the resolution must close the stall that opened: {events:?}"
                );
            }
            other => panic!("expected the resolution second, got {other:?}"),
        }
        drop(events);
        probe_task.abort();
    }

    /// The wedge that the operator deployment misread as a recovery: the parked probe resolves
    /// because the actor's command channel CLOSED, not because the loop
    /// drained. That must page `ActorLoopTerminated`, never
    /// `ActorLoopRecovered`, must mark the shared health terminated so every
    /// delivery fails fast, and must end the probe (nothing is left to watch).
    #[tokio::test(start_paused = true)]
    async fn channel_closed_on_parked_probe_is_termination_not_recovery() {
        let (slot, captured) = capturing_error_hook_slot();
        let health = crate::actor_loop_health::ActorLoopHealth::shared();
        let probes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = probes.clone();
        let probe_task = tokio::spawn(run_actor_loop_probe(
            move || {
                counted.fetch_add(1, Ordering::SeqCst);
                async {
                    // Past the 30s budget, then the actor dies under the
                    // parked command.
                    tokio::time::sleep(Duration::from_secs(50)).await;
                    Err(MobError::ActorCommandChannelClosed)
                }
            },
            slot,
            Arc::clone(&health),
            Duration::from_mins(1),
            Duration::from_secs(30),
        ));

        tokio::time::sleep(Duration::from_mins(2)).await;
        tokio::task::yield_now().await;

        let events = captured.lock().await;
        assert_eq!(
            events.len(),
            2,
            "one stall page then one termination: {events:?}"
        );
        assert!(
            matches!(
                &events[0],
                ErrorEvent::ActorLoopStalled {
                    stall_id: Some(1),
                    ..
                }
            ),
            "the stall opens first: {events:?}"
        );
        match &events[1] {
            ErrorEvent::ActorLoopTerminated { stall_id, detail } => {
                assert_eq!(*stall_id, Some(1), "termination names the stall it closed");
                assert!(
                    detail.contains("command channel closed"),
                    "detail carries the channel-closed evidence: {detail}"
                );
            }
            other => panic!("expected ActorLoopTerminated, got {other:?}"),
        }
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, ErrorEvent::ActorLoopRecovered { .. })),
            "a dead actor must NEVER be reported as recovered: {events:?}"
        );
        drop(events);
        assert!(
            matches!(
                health.snapshot(),
                crate::actor_loop_health::ActorLoopHealthState::Terminated {
                    stall_id: Some(1),
                    ..
                }
            ),
            "shared health must read terminated: {:?}",
            health.snapshot()
        );
        // The probe ended: many more intervals produce no further round trips.
        tokio::time::sleep(Duration::from_mins(10)).await;
        assert_eq!(
            probes.load(Ordering::SeqCst),
            1,
            "a terminated loop has nothing left to probe"
        );
        assert!(
            probe_task.is_finished(),
            "the probe task must end on termination"
        );
    }

    /// meerkat 0.8.33's `MobHandle::status` launders the typed channel-closed
    /// variants into `MobError::Internal(..)` when the phase watch is not
    /// terminal. The classification must see through that, or a laundered
    /// termination reads as a live loop answering with an error.
    #[test]
    fn laundered_channel_closed_text_classifies_as_termination() {
        let laundered = MobError::Internal(format!(
            "{}; last actor-published phase is Running, so the phase watch is not terminal \
             lifecycle authority",
            MobError::ActorCommandChannelClosed
        ));
        assert!(actor_terminated_detail(&Err(laundered)).is_some());
        assert!(actor_terminated_detail(&Err(MobError::ActorReplyChannelClosed)).is_some());
        assert!(actor_terminated_detail(&Err(MobError::ActorCommandChannelClosed)).is_some());
        // A typed refusal the actor ANSWERED with is a live loop.
        assert!(
            actor_terminated_detail(&Err(MobError::Internal(
                "scope denied for this command".to_string()
            )))
            .is_none()
        );
        assert!(actor_terminated_detail(&Ok(MobState::Running)).is_none());
    }

    /// A closed channel on a FRESH round trip (no stall open) is still a
    /// termination with no stall to correlate, and still fails deliveries.
    #[tokio::test(start_paused = true)]
    async fn channel_closed_on_fresh_probe_terminates_without_a_stall_id() {
        let (slot, captured) = capturing_error_hook_slot();
        let health = crate::actor_loop_health::ActorLoopHealth::shared();
        let probe_task = tokio::spawn(run_actor_loop_probe(
            || std::future::ready(Err(MobError::ActorReplyChannelClosed)),
            slot,
            Arc::clone(&health),
            Duration::from_mins(1),
            Duration::from_secs(30),
        ));
        tokio::time::sleep(Duration::from_secs(65)).await;
        tokio::task::yield_now().await;
        let events = captured.lock().await;
        assert_eq!(events.len(), 1, "{events:?}");
        assert!(
            matches!(
                &events[0],
                ErrorEvent::ActorLoopTerminated { stall_id: None, .. }
            ),
            "{events:?}"
        );
        drop(events);
        assert!(health.snapshot().refuses_admission());
        assert!(probe_task.is_finished());
    }

    /// The health seam mirrors the probe's verdict exactly: stalled while the
    /// round trip is parked, live again on the correlated resolution.
    #[tokio::test(start_paused = true)]
    async fn health_reads_stalled_while_parked_and_live_after_recovery() {
        let (slot, _captured) = capturing_error_hook_slot();
        let health = crate::actor_loop_health::ActorLoopHealth::shared();
        let probe_task = tokio::spawn(run_actor_loop_probe(
            || async {
                tokio::time::sleep(Duration::from_secs(50)).await;
                Ok(MobState::Running)
            },
            slot,
            Arc::clone(&health),
            Duration::from_mins(1),
            Duration::from_secs(30),
        ));

        // Interval (60s) + budget (30s) + slack: the stall is open.
        tokio::time::sleep(Duration::from_secs(95)).await;
        tokio::task::yield_now().await;
        assert_eq!(
            health.snapshot().open_stall_id(),
            Some(1),
            "the delivery path must see the open stall: {:?}",
            health.snapshot()
        );

        // The parked round trip answers at 110s.
        tokio::time::sleep(Duration::from_secs(20)).await;
        tokio::task::yield_now().await;
        assert_eq!(
            health.snapshot(),
            crate::actor_loop_health::ActorLoopHealthState::Live,
            "recovery must reopen the delivery path"
        );
        probe_task.abort();
    }

    /// The default sink must log a termination at ERROR with the restart
    /// instruction, never at INFO like a recovery.
    #[test]
    fn termination_is_logged_as_an_error_naming_the_restart() {
        let terminated = ErrorEvent::ActorLoopTerminated {
            stall_id: Some(4),
            detail: "mob actor command channel closed".to_string(),
        };
        let ((), logged) = capture_tracing(|| log_error_event(&terminated, true));
        assert!(logged.contains("ERROR"), "{logged}");
        assert!(
            logged.contains("process must restart") && logged.contains("NOT a recovery"),
            "the operator must be told the loop is gone, not recovered: {logged}"
        );
    }

    #[test]
    fn probe_env_knob_parses_and_clamps() {
        assert_eq!(
            parse_probe_secs(None, ACTOR_LOOP_PROBE_INTERVAL),
            Duration::from_mins(1)
        );
        assert_eq!(
            parse_probe_secs(Some("120"), ACTOR_LOOP_PROBE_INTERVAL),
            Duration::from_mins(2)
        );
        assert_eq!(
            parse_probe_secs(Some(" 15 "), ACTOR_LOOP_PROBE_BUDGET),
            Duration::from_secs(15)
        );
        assert_eq!(
            parse_probe_secs(Some("0"), ACTOR_LOOP_PROBE_BUDGET),
            Duration::from_secs(1)
        );
        assert_eq!(
            parse_probe_secs(Some("999999"), ACTOR_LOOP_PROBE_BUDGET),
            Duration::from_hours(1)
        );
        assert_eq!(
            parse_probe_secs(Some("junk"), ACTOR_LOOP_PROBE_BUDGET),
            ACTOR_LOOP_PROBE_BUDGET
        );
    }

    const IDLE_WORKER: &str = "worker";

    /// A runtime-backed mob (the builder's ephemeral shape) with one idle
    /// turn-driven member, seated while no console forwarder exists yet: the
    /// post-restore window in which the forwarder has not attached to a live
    /// member.
    async fn mob_with_idle_worker(
        mob_id: &str,
        temp_dir: &tempfile::TempDir,
    ) -> (MobRuntime, meerkat_core::types::SessionId) {
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"{mob_id}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\
             external_addressable = true\n\n[profiles.worker.tools]\ncomms = true\n"
        ))
        .expect("mob definition");
        let spec = MobBootstrapSpec::ephemeral_runtime_backed_inner(
            definition,
            meerkat_mob::MobStorage::in_memory(),
            temp_dir.path().to_path_buf(),
            16,
            None,
            None,
            None,
            None,
            crate::mob_handle_runtime::CapabilityFlags::default(),
            None,
            None,
        )
        .expect("bootstrap spec")
        .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(Arc::new(meerkat_client::TestClient::default())),
        });
        // A row of this fixture makes a child mob by a host's create, in
        // the place of an agent's.
        let mob_runtime = MobRuntime::bootstrap(spec)
            .await
            .expect("bootstrap mob runtime");
        let handle = mob_runtime.handle();
        let mut member = SpawnMemberSpec::new(
            ProfileName::from("worker"),
            AgentIdentity::from(IDLE_WORKER),
        );
        member.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        handle.ensure_member(member).await.expect("seat worker");
        let session_id = handle
            .resolve_bridge_session_id(&AgentIdentity::from(IDLE_WORKER))
            .await
            .expect("worker session binding");
        (mob_runtime, session_id)
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn legacy_plain_send_reports_once_for_its_uninterrupted_session() {
        use crate::cross_mob_source::{CrossMobSource, REPORT_RECEIVED_EVENT, ReceivingReport};
        use crate::identity_first::core_test_bridge::{CoreReadsBridge, bind_live};
        use crate::identity_first::{BridgeDelivery, BridgeError};
        use meerkat_core::types::HandlingMode;
        use tokio::sync::mpsc::error::TryRecvError;

        let directory = tempfile::tempdir().expect("temporary mob directory");
        let (mob, session) = mob_with_idle_worker("legacy-source-event", &directory).await;
        let handle = mob.handle();
        let scope = handle
            .capture_member_delivery_scope(&AgentIdentity::from(IDLE_WORKER))
            .await
            .expect("native worker scope");
        let identity = crate::identity_first::AgentIdentity::parse(IDLE_WORKER).expect("identity");
        let generation = scope.generation().get();
        for (alias_generation, reported, expect_notice, addressed) in [
            (generation, session.clone(), true, false),
            (generation, session.clone(), true, true),
            (generation, meerkat_core::SessionId::new(), false, true),
            (generation + 1, session.clone(), false, false),
        ] {
            let bridge = CoreReadsBridge::with_deliveries();
            let target = bind_live(
                &bridge.core,
                &identity,
                &ProfileName::from("worker"),
                alias_generation,
                Some(reported.clone()),
            )
            .expect("legacy worker binding");
            let (tx, mut rx) = tokio::sync::mpsc::channel(4);
            let events = HostMemberEvents(tx);
            let source = CrossMobSource::Mob;
            let plain = ReceivingReport::new(Some(&events), &handle, source, None);
            let delivery = BridgeDelivery::new(
                meerkat_core::ContentInput::Text("ordinary message".into()),
                HandlingMode::Queue,
            );
            let answer = if addressed {
                plain
                    .deliver_to_member(&bridge, &identity, &target, delivery.clone())
                    .await
                    .expect("addressed legacy session answer")
            } else {
                plain
                    .deliver(&bridge, &target, delivery.clone())
                    .await
                    .expect("bridge session answer")
            };
            assert_eq!(answer, reported);
            assert_eq!(bridge.delivered(), std::slice::from_ref(&target));
            if expect_notice {
                let event = rx
                    .try_recv()
                    .expect("ordinary legacy send publishes its source");
                assert_eq!(event.event_type, REPORT_RECEIVED_EVENT);
                assert_eq!(event.mob_id, *handle.mob_id());
                assert_eq!(event.mob_incarnation, handle.incarnation());
                assert_eq!(event.runtime_id, *scope.runtime_id());
                assert_eq!(event.payload, source.event_payload());
            }
            assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
            let report = serde_json::from_value(serde_json::json!({"status":"blocked"}))
                .expect("sender report");
            let tagged = ReceivingReport::new(Some(&events), &handle, source, Some(report));
            assert!(matches!(
                tagged.deliver(&bridge, &target, delivery).await,
                Err(BridgeError::Unsupported {
                    operation: crate::identity_first::bridge::RECIPIENT_RECEIPT_DELIVERY
                })
            ));
            assert_eq!(bridge.delivered(), [target]);
            assert!(matches!(rx.try_recv(), Err(TryRecvError::Empty)));
        }
        handle.shutdown().await.expect("shut down mob");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn legacy_plain_forwarder_error_after_admission_never_reloads_or_resends() {
        use crate::cross_mob_source::{CrossMobSource, REPORT_RECEIVED_EVENT, ReceivingReport};
        use crate::identity_first::core_test_bridge::{CoreReadsBridge, register_live};
        use crate::identity_first::{
            DurabilityPolicy, IdentityRuntime, IdentityRuntimeConfig, IdentityRuntimeError,
            LocalContinuityStore, LocalLeaseProvider,
        };

        let directory = tempfile::tempdir().expect("temporary mob directory");
        let (mob, session) = mob_with_idle_worker("forwarded-source-event", &directory).await;
        let handle = mob.handle();
        let scope = handle
            .capture_member_delivery_scope(&AgentIdentity::from(IDLE_WORKER))
            .await
            .expect("native worker scope");
        let identity =
            crate::identity_first::AgentIdentity::parse(IDLE_WORKER).expect("worker identity");
        for (clone_target, expected_fate) in [(false, "was admitted"), (true, "admission unknown")]
        {
            let bridge = Arc::new(CoreReadsBridge::failing_forwarder(
                handle.observer(),
                clone_target,
            ));
            let runtime = Arc::new(IdentityRuntime::new(IdentityRuntimeConfig {
                continuity_store: Arc::new(
                    LocalContinuityStore::in_memory().expect("temporary continuity store"),
                ),
                lease_provider: Arc::new(LocalLeaseProvider::new()),
                runtime_instance_id: "forwarded-source-event".into(),
                has_runtime_store: true,
                durability_policy: DurabilityPolicy::SyncWriteThrough,
                bridge: Some(bridge.clone()),
                default_timeout: None,
            }));
            let alias = register_live(
                &runtime,
                &bridge.core,
                super::held_identity_test_support::member(&identity),
                scope.generation().get(),
                session.clone(),
            )
            .await
            .expect("registered live identity");
            let (tx, mut rx) = tokio::sync::mpsc::channel(4);
            let events = HostMemberEvents(tx);
            let source = CrossMobSource::Mob;
            // Record an actual earlier refusal at this identity door. The plain
            // call below is not known to have succeeded, so it must not clear it.
            let report = serde_json::from_value(serde_json::json!({"status":"blocked"}))
                .expect("sender report");
            let tagged = ReceivingReport::new(Some(&events), &handle, source, Some(report));
            let refused = runtime
                .send_through_identity_door(
                    &identity,
                    alias.as_str(),
                    &meerkat_core::ContentInput::Text("tagged message".into()),
                    Some(tagged),
                )
                .await
                .expect_err("tagged send requires a recipient receipt");
            let previous = runtime
                .member_health(&identity)
                .await
                .expect("health after refusal")
                .last_delivery_error
                .expect("tagged refusal recorded");
            assert_eq!(previous.detail, refused.to_string());
            assert!(bridge.delivered().is_empty());
            let plain = ReceivingReport::new(Some(&events), &handle, source, None);
            let err = runtime
                .send_through_identity_door(
                    &identity,
                    alias.as_str(),
                    &meerkat_core::ContentInput::Text("ordinary message".into()),
                    Some(plain),
                )
                .await
                .expect_err("wrapper has no session answer");
            assert!(
                matches!(err, IdentityRuntimeError::Internal(ref detail) if detail.contains(expected_fate) && detail.contains("turn outcome unknown; do not resend")),
                "{err}"
            );
            assert_eq!(bridge.delivered(), [alias]);
            let health = runtime
                .member_health(&identity)
                .await
                .expect("member health");
            assert!(health.last_reload.is_none());
            assert_eq!(
                health.last_delivery_error,
                Some(previous),
                "no successful delivery or new classified failure"
            );
            if !clone_target {
                let event = rx
                    .try_recv()
                    .expect("event for the witnessed native admission");
                assert_eq!(event.event_type, REPORT_RECEIVED_EVENT);
                assert_eq!(event.mob_id, *handle.mob_id());
                assert_eq!(event.mob_incarnation, handle.incarnation());
                assert_eq!(event.runtime_id, *scope.runtime_id());
                assert_eq!(event.payload, source.event_payload());
            }
            assert!(matches!(
                rx.try_recv(),
                Err(tokio::sync::mpsc::error::TryRecvError::Empty)
            ));
        }
        handle.shutdown().await.expect("shut down mob");
    }

    /// Run one worker turn and return meerkat's own events for it, observed
    /// on a test-owned subscription opened before the send.
    async fn run_worker_turn(
        handle: &MobHandle,
        content: &str,
    ) -> Vec<meerkat_core::event::EventEnvelope<AgentEvent>> {
        let mut probe = handle
            .subscribe_agent_events(&AgentIdentity::from(IDLE_WORKER))
            .await
            .expect("probe subscription");
        crate::mob_handle_runtime::send_message_on_mob(handle, IDLE_WORKER, content)
            .await
            .expect("send to worker");
        let mut events = Vec::new();
        tokio::time::timeout(crate::test_wait::STRUCTURAL_BACKSTOP, async {
            while let Some(event) = probe.next().await {
                let terminal = matches!(
                    event.payload,
                    AgentEvent::RunCompleted { .. } | AgentEvent::RunFailed { .. }
                );
                events.push(event);
                if terminal {
                    break;
                }
            }
        })
        .await
        .expect("worker turn reaches a terminal");
        assert!(
            matches!(
                events.last().map(|event| &event.payload),
                Some(AgentEvent::RunCompleted { .. })
            ),
            "worker turn completes: {events:?}"
        );
        events
    }

    /// A run that started, and finished, before the console forwarder
    /// existed still reaches the console timeline with meerkat's own
    /// sequence, and so does the next run: the forwarder replays the actor's
    /// retained events from its first.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn console_forwarder_delivers_runs_that_started_before_it_attached() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let (mob_runtime, session_id) =
            mob_with_idle_worker("console-replay-first-run", &temp_dir).await;
        let handle = mob_runtime.handle();
        let first_run = run_worker_turn(&handle, "probe-1").await;
        let first_terminal_seq = first_run.last().expect("first run events").seq;

        let module_runtime = std::thread::spawn(|| {
            start_meta_runtime_with_options(
                MetaConfig {
                    modules: vec![],
                    discovery: crate::types::DiscoverySpec {
                        namespace: "console-replay-first-run".to_string(),
                        modules: vec![],
                    },
                    pre_spawn: vec![],
                },
                Vec::new(),
                Duration::from_secs(2),
                RuntimeOptions::default(),
            )
        })
        .join()
        .expect("module runtime thread")
        .expect("module runtime");
        let runtime = UnifiedRuntime::from_parts(
            mob_runtime,
            module_runtime,
            Arc::new(InMemoryMetadataStore::new()),
            mob_entries::MobEntries::new(),
        )
        .await;

        let second_run = run_worker_turn(&handle, "probe-2").await;
        let second_terminal_seq = second_run.last().expect("second run events").seq;

        let worker_frames =
            async || -> Vec<crate::console_contracts::ConsoleIdentityEventEnvelope> {
                runtime
                    .drain_mob_agent_events()
                    .await
                    .expect("drain member events");
                runtime
                    .console_events()
                    .replay_all(None)
                    .await
                    .expect("console replay")
                    .into_iter()
                    .filter(|frame| frame.identity == IDLE_WORKER)
                    .collect()
            };
        crate::test_wait::poll_until(
            "probe-2's terminal reaches the console timeline",
            crate::test_wait::STRUCTURAL_BACKSTOP,
            async || {
                worker_frames().await.iter().any(|frame| {
                    frame.event_type == "interaction_complete"
                        && frame.data.get("session_id") == Some(&json!(session_id))
                        && frame.data.get("source_sequence") == Some(&json!(second_terminal_seq))
                })
            },
        )
        .await;
        let frames = worker_frames().await;

        let run_started_prompts: Vec<Option<String>> = frames
            .iter()
            .filter(|frame| frame.event_type == "run_started")
            .map(|frame| {
                frame
                    .data
                    .get("input")
                    .cloned()
                    .and_then(|input| {
                        serde_json::from_value::<meerkat_core::types::RunInput>(input).ok()
                    })
                    .and_then(|input| input.prompt_text())
            })
            .collect();
        assert_eq!(
            run_started_prompts,
            vec![Some("probe-1".to_string()), Some("probe-2".to_string())],
            "both runs start on the console timeline, in order"
        );

        let mut first_run_sequences: Vec<u64> = frames
            .iter()
            .filter(|frame| frame.data.get("session_id") == Some(&json!(session_id)))
            .filter_map(|frame| {
                frame
                    .data
                    .get("source_sequence")
                    .and_then(serde_json::Value::as_u64)
            })
            .filter(|seq| *seq <= first_terminal_seq)
            .collect();
        first_run_sequences.sort_unstable();
        assert_eq!(
            first_run_sequences,
            (1..=first_terminal_seq).collect::<Vec<_>>(),
            "the pre-attach run arrives complete from meerkat's first sequence"
        );

        runtime.shutdown().await;
    }

    /// The forwarder's subscription, opened after the member's first run
    /// already finished, names the member's actor and starts at that run's
    /// `RunStarted`; a lapsed subscribe backoff is cleared by it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn reconcile_attaches_from_the_actors_first_event_after_a_finished_run() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let (mob_runtime, _session_id) =
            mob_with_idle_worker("console-replay-backoff", &temp_dir).await;
        let handle = mob_runtime.handle();
        run_worker_turn(&handle, "probe-1").await;

        let entry = handle
            .list_members_including_retiring()
            .await
            .into_iter()
            .find(|entry| entry.agent_identity == IDLE_WORKER)
            .expect("worker roster entry");
        let (runtime_id, fence_token) = entry.binding_atoms().expect("worker binding atoms");
        let key = TrackedAgentEventStream {
            mob_id: handle.mob_id().to_string(),
            durable_identity: durable_identity_label(&entry.labels),
            member_identity: entry.agent_identity.clone(),
            runtime_id,
            fence_token,
        };
        let mut tracked = AttachedStreams::default();
        let mut subscribe_failures = HashMap::from([(
            key.clone(),
            SubscribeBackoff {
                next_attempt: Some(tokio::time::Instant::now()),
                consecutive_failures: 1,
            },
        )]);
        let mut streams: SelectAll<TaggedAgentEventStream> = SelectAll::new();

        Box::pin(reconcile_agent_event_streams(
            &handle,
            &None,
            &mut tracked,
            &mut subscribe_failures,
            &mut streams,
            None,
        ))
        .await;

        assert!(
            tracked
                .current
                .get(&key)
                .is_some_and(|attachment| attachment.actor.is_some()),
            "the subscription names the member's actor"
        );
        assert!(
            subscribe_failures.is_empty(),
            "the subscription clears the lapsed backoff"
        );
        let first = tokio::time::timeout(Duration::from_secs(5), streams.next())
            .await
            .expect("attached stream yields")
            .expect("attached stream open");
        let ForwardedAgentEvent::Event(event, _) = first else {
            panic!("attached stream closed before yielding the first run");
        };
        let (_, _, _, envelope, _, _) = *event;
        assert!(
            matches!(envelope.payload, AgentEvent::RunStarted { .. }),
            "the stream starts at the finished run's start, got {:?}",
            envelope.payload
        );
        assert_eq!(envelope.seq, 1);

        drop(streams);
        let _ = handle.shutdown().await;
    }

    /// A member rebound (new binding atoms) onto the same live actor keeps
    /// its stream: the reconciler re-keys it instead of opening a
    /// second stream to that actor, and attributes its events to the new
    /// binding from then on.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn reconcile_rekeys_a_stream_onto_a_same_actor_rebinding() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let (mob_runtime, _session_id) =
            mob_with_idle_worker("console-replay-rekey", &temp_dir).await;
        let handle = mob_runtime.handle();
        let mut tracked = AttachedStreams::default();
        let mut subscribe_failures = HashMap::new();
        let mut streams: SelectAll<TaggedAgentEventStream> = SelectAll::new();
        Box::pin(reconcile_agent_event_streams(
            &handle,
            &None,
            &mut tracked,
            &mut subscribe_failures,
            &mut streams,
            None,
        ))
        .await;
        let (key, attachment) = tracked
            .current
            .drain()
            .next()
            .expect("the worker's stream attached");
        assert!(attachment.actor.is_some());
        let generation = attachment.generation;

        // The same stream, tracked under atoms the roster no longer
        // lists: the member's previous binding onto this actor.
        let mut previous = key.clone();
        previous.fence_token = FenceToken::new(key.fence_token.get() + 1_000);
        {
            let mut attribution = lock_attribution(&attachment.attribution);
            let role = attribution.role.clone();
            *attribution = StreamAttribution::new(previous.clone(), role);
        }
        tracked.current.insert(previous, attachment);

        Box::pin(reconcile_agent_event_streams(
            &handle,
            &None,
            &mut tracked,
            &mut subscribe_failures,
            &mut streams,
            None,
        ))
        .await;

        assert_eq!(tracked.current.len(), 1);
        let rekeyed = tracked
            .current
            .get(&key)
            .expect("the live binding tracks the stream");
        assert_eq!(
            rekeyed.generation, generation,
            "the same stream was re-keyed, not a second subscription opened"
        );
        assert_eq!(streams.len(), 1, "one stream to the actor");

        run_worker_turn(&handle, "probe-1").await;
        let first = tokio::time::timeout(crate::test_wait::STRUCTURAL_BACKSTOP, streams.next())
            .await
            .expect("re-keyed stream yields")
            .expect("re-keyed stream open");
        let ForwardedAgentEvent::Event(event, _) = first else {
            panic!("re-keyed stream closed");
        };
        let (runtime_id, fence_token, _, envelope, _, _) = *event;
        assert!(matches!(envelope.payload, AgentEvent::RunStarted { .. }));
        assert_eq!(
            (runtime_id, fence_token),
            (key.runtime_id.clone(), key.fence_token),
            "events carry the new binding"
        );

        drop(streams);
        let _ = handle.shutdown().await;
    }

    /// A member whose mob is shutting down is neither retried nor warned
    /// about: its stream closing and its re-subscribe failing are the
    /// teardown, not a spawn race. The closed stream re-runs the pass, as in
    /// the forwarder task. How far the teardown got decides what that pass
    /// meets, and the row holds either way: a member its mob already
    /// released (no longer materialized) is skipped with nothing attempted,
    /// and one still live is refused once and parked with no retry deadline
    /// and one debug line. A later pass does not try again, nothing
    /// attaches, and nothing is logged above debug.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn reconcile_neither_retries_nor_warns_for_a_member_of_a_mob_shutting_down() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let (mob_runtime, _session_id) =
            mob_with_idle_worker("console-teardown-member", &temp_dir).await;
        let handle = mob_runtime.handle();
        let mut forwarder = DrivenForwarder::new();
        forwarder.reconcile(&handle, &None).await;
        assert_eq!(
            forwarder.tracked.current.len(),
            1,
            "the worker's stream attached"
        );

        // The teardown the runtime's shutdown drives: Stop, then the mob's
        // terminal shutdown, which ends the worker's session and its stream.
        handle.stop().await.expect("stop the mob");
        let shutdown_handle = handle.clone();
        let shutdown = tokio::spawn(async move { shutdown_handle.shutdown().await });
        let (closed_key, generation) = loop {
            if let ForwardedAgentEvent::Closed(key, generation) = forwarder.next().await {
                break (key, generation);
            }
        };
        assert!(forwarder.tracked.close(&closed_key, generation));

        let writer = CaptureWriter::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(writer.clone())
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .finish();
        // A second registered dispatcher keeps callsite interest computed for
        // every dispatcher, so a callsite another test's thread reached first
        // still records here.
        let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        let guard = tracing::subscriber::set_default(subscriber);
        forwarder.reconcile(&handle, &None).await;
        let parked_after_first_pass = forwarder.subscribe_failures.contains_key(&closed_key);
        forwarder.reconcile(&handle, &None).await;
        drop(guard);
        let logged = writer.contents();
        let _ = shutdown.await;

        let retry = earliest_backoff_attempt(&forwarder.subscribe_failures);
        assert!(
            retry.is_none() && !logged.contains("will retry with backoff"),
            "a member of a mob shutting down is neither retried (next attempt \
             {retry:?}) nor warned about: {logged}"
        );
        assert!(
            forwarder.tracked.current.is_empty(),
            "nothing attaches to a member being torn down"
        );
        assert_eq!(
            logged.matches("not retrying").count(),
            usize::from(parked_after_first_pass),
            "a parked member logs one debug line and a skipped one none, and the second \
             pass does not try again: {logged}"
        );
    }

    /// A member parked by its mob's teardown is tried again once the mob
    /// runs: the park holds only while the mob is stopping or stopped.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn reconcile_tries_a_parked_member_again_once_its_mob_runs() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let (mob_runtime, _session_id) =
            mob_with_idle_worker("console-parked-member", &temp_dir).await;
        let handle = mob_runtime.handle();
        let entry = handle
            .list_members_including_retiring()
            .await
            .into_iter()
            .find(|entry| entry.agent_identity == IDLE_WORKER)
            .expect("worker roster entry");
        let (runtime_id, fence_token) = entry.binding_atoms().expect("worker binding atoms");
        let key = TrackedAgentEventStream {
            mob_id: handle.mob_id().to_string(),
            durable_identity: durable_identity_label(&entry.labels),
            member_identity: entry.agent_identity.clone(),
            runtime_id,
            fence_token,
        };
        let mut forwarder = DrivenForwarder::new();
        forwarder.subscribe_failures.insert(
            key.clone(),
            SubscribeBackoff {
                next_attempt: None,
                consecutive_failures: 0,
            },
        );
        assert_eq!(
            earliest_backoff_attempt(&forwarder.subscribe_failures),
            None,
            "a parked member schedules no retry"
        );

        forwarder.reconcile(&handle, &None).await;

        assert!(
            forwarder.tracked.current.contains_key(&key),
            "the running mob's member attached"
        );
        assert!(forwarder.subscribe_failures.is_empty());
        drop(forwarder);
        let _ = handle.shutdown().await;
    }

    /// Only a mob that says it stops parks its members: a closed admission,
    /// or a Stopped, Completed or Destroyed phase. A mob that runs and admits
    /// is no teardown, whatever its actor answered.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn only_a_mob_that_stops_or_closes_admission_parks_its_members() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let (standing_down, _) = mob_with_idle_worker("console-park-stand-down", &temp_dir).await;
        let handle = standing_down.handle();
        assert!(
            !mob_is_stopping_or_stopped(&handle),
            "a mob that runs and admits"
        );
        handle
            .close_admission(meerkat_mob::MobAdmissionCloseReason::StandDown)
            .await
            .expect("close admission");
        assert!(mob_is_stopping_or_stopped(&handle), "a mob standing down");
        let _ = handle.shutdown().await;

        let other_dir = tempfile::tempdir().expect("temp dir");
        let (stopped, _) = mob_with_idle_worker("console-park-stopped", &other_dir).await;
        let handle = stopped.handle();
        handle.stop().await.expect("stop the mob");
        assert!(mob_is_stopping_or_stopped(&handle), "a stopped mob");
        let _ = handle.shutdown().await;
    }

    /// A member of a destroyed mob leaves the subscribe bookkeeping once the
    /// roster drops it: the pass prunes every entry whose member it no
    /// longer lists, a parked one included.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn reconcile_prunes_a_destroyed_mobs_parked_member() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let (mob_runtime, _session_id) =
            mob_with_idle_worker("console-destroyed-member", &temp_dir).await;
        let handle = mob_runtime.handle();
        let entry = handle
            .list_members_including_retiring()
            .await
            .into_iter()
            .find(|entry| entry.agent_identity == IDLE_WORKER)
            .expect("worker roster entry");
        let (runtime_id, fence_token) = entry.binding_atoms().expect("worker binding atoms");
        let key = TrackedAgentEventStream {
            mob_id: handle.mob_id().to_string(),
            durable_identity: durable_identity_label(&entry.labels),
            member_identity: entry.agent_identity.clone(),
            runtime_id,
            fence_token,
        };
        let mut forwarder = DrivenForwarder::new();
        forwarder.subscribe_failures.insert(
            key,
            SubscribeBackoff {
                next_attempt: None,
                consecutive_failures: 0,
            },
        );

        handle.destroy().await.expect("destroy the mob");
        assert_eq!(handle.status_observation_snapshot(), MobState::Destroyed);
        forwarder.reconcile(&handle, &None).await;

        assert!(
            forwarder.subscribe_failures.is_empty(),
            "the destroyed mob's member was pruned ({} entries left)",
            forwarder.subscribe_failures.len()
        );
        assert!(forwarder.tracked.current.is_empty());
    }

    const RESTART_MEMBER: &str = "lead-1";

    /// One gateway-shaped boot against a durable store: a persistent spec,
    /// `UnifiedRuntime::bootstrap` (which starts the console forwarder), then
    /// identity-first activation and restore, which revives the persisted
    /// member.
    async fn boot_identity_first_persistent(
        mob_id: &str,
        mob_path: &std::path::Path,
        state_root: &std::path::Path,
    ) -> (UnifiedRuntime, Arc<crate::identity_first::IdentityRuntime>) {
        let boot = boot_persistent_before_activation(mob_id, mob_path, state_root).await;
        let identity_runtime = boot.identity_runtime.clone();
        let runtime = boot.activate().await;
        (runtime, identity_runtime)
    }

    /// A booted persistent runtime whose identity-first restore has not run
    /// yet: the window in which the console forwarder already exists and the
    /// persisted member is listed Active with its restored binding, but no
    /// live actor serves its session.
    struct PersistentBootBeforeActivation {
        runtime: UnifiedRuntime,
        identity_runtime: Arc<crate::identity_first::IdentityRuntime>,
        context: Arc<crate::identity_first::IdentityFirstRuntimeContext>,
        roster: Vec<crate::identity_first::DurableAgentSpec>,
    }

    impl PersistentBootBeforeActivation {
        async fn activate(self) -> UnifiedRuntime {
            let Self {
                mut runtime,
                context,
                roster,
                ..
            } = self;
            runtime
                .install_and_bootstrap_identity_first_context(context, &roster)
                .await
                .expect("activate and restore identity-first runtime");
            runtime
        }
    }

    async fn boot_persistent_before_activation(
        mob_id: &str,
        mob_path: &std::path::Path,
        state_root: &std::path::Path,
    ) -> PersistentBootBeforeActivation {
        boot_persistent_before_activation_with_client(
            mob_id,
            mob_path,
            state_root,
            Arc::new(meerkat_client::TestClient::default()),
            None,
            None,
        )
        .await
    }

    /// [`boot_persistent_before_activation`] whose members are built on
    /// `default_llm_client`, whose identity context carries `customizer`, as
    /// a host composing with [`UnifiedRuntime::bootstrap`] hands it one, and
    /// whose spec declares `declared`
    /// ([`MobBootstrapSpec::with_agent_customizer`]).
    async fn boot_persistent_before_activation_with_client(
        mob_id: &str,
        mob_path: &std::path::Path,
        state_root: &std::path::Path,
        default_llm_client: Arc<dyn meerkat_client::LlmClient>,
        customizer: Option<Arc<dyn crate::identity_first::AgentCustomizer>>,
        declared: Option<Arc<dyn crate::identity_first::AgentCustomizer>>,
    ) -> PersistentBootBeforeActivation {
        use crate::identity_first::{
            AgentAddressability, AgentRuntimeServices, ContinuityStore, DurabilityPolicy,
            DurableAgentSpec, IdentityFirstRuntimeContext, IdentityRuntime, IdentityRuntimeConfig,
            LocalContinuityStore, LocalLeaseProvider, MobSessionBridge, MutableRosterProvider,
        };

        std::fs::create_dir_all(state_root).expect("state root");
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"{mob_id}\"\n\n[profiles.lead]\nmodel = \"gpt-5.5\"\n\
             external_addressable = true\nruntime_mode = \"turn_driven\"\n\n\
             [profiles.lead.tools]\ncomms = true\n"
        ))
        .expect("mob definition");
        let (storage, provenance) =
            crate::mob_composition_manifest::persistent_mob_storage(mob_path.to_path_buf())
                .expect("open persistent mob storage");
        let spec = MobBootstrapSpec::persistent(
            definition,
            storage,
            provenance,
            state_root.to_path_buf(),
            16,
        )
        .await
        .expect("compose persistent Meta stores")
        // These restarts happen in one process. A durable child-mob default
        // would hold `<state>/mobs` for the process lifetime and refuse the
        // successor, so child mobs stay process-bound here.
        .with_child_mob_storage(crate::ChildMobStorage::ProcessBound)
        .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(default_llm_client),
        });
        let spec = match declared {
            Some(declared) => spec.with_agent_customizer(declared),
            None => spec,
        };
        let runtime = UnifiedRuntime::bootstrap(
            spec,
            MetaConfig {
                modules: Vec::new(),
                discovery: crate::types::DiscoverySpec {
                    namespace: mob_id.to_string(),
                    modules: Vec::new(),
                },
                pre_spawn: Vec::new(),
            },
            Duration::from_secs(2),
        )
        .await
        .expect("bootstrap unified runtime");
        let roster = vec![DurableAgentSpec {
            identity: crate::identity_first::AgentIdentity::parse(RESTART_MEMBER)
                .expect("identity"),
            profile: ProfileName::from("lead"),
            addressability: AgentAddressability::Addressable,
            display_name: None,
            labels: BTreeMap::new(),
            context: None,
            additional_instructions: Vec::new(),
            initial_message: None,
            runtime_mode_override: None,
            backend: None,
            binding: None,
            placement: None,
        }];
        let continuity_store = Arc::new(
            LocalContinuityStore::open(state_root.join("identity-continuity.sqlite3"))
                .expect("open identity continuity store"),
        );
        let identity_runtime = Arc::new(
            IdentityRuntime::new(IdentityRuntimeConfig {
                continuity_store: continuity_store as Arc<dyn ContinuityStore>,
                lease_provider: Arc::new(LocalLeaseProvider::new()),
                runtime_instance_id: format!("{mob_id}-instance"),
                has_runtime_store: true,
                durability_policy: DurabilityPolicy::SyncWriteThrough,
                bridge: Some(Arc::new(
                    MobSessionBridge::with_session_service(
                        // The gateways' raw bootstrap wiring: the composition's
                        // own bridge and services are non-owning back-edges (D67).
                        crate::gateway_wiring::identity_mob_handle(&runtime),
                        runtime
                            .mob_runtime()
                            .session_service()
                            .cloned()
                            .expect("persistent runtime has a session service"),
                    )
                    // As the gateways do: the concrete session owner's actor
                    // operations.
                    .with_controller_pin_source(
                        runtime
                            .mob_runtime()
                            .controller_pin_source()
                            .expect("the persistent runtime records its session owner"),
                    ),
                )),
                default_timeout: None,
            })
            .with_runtime_services(AgentRuntimeServices::new(
                crate::gateway_wiring::identity_mob_handle(&runtime),
            )),
        );
        let context = Arc::new(IdentityFirstRuntimeContext::new(
            identity_runtime.clone(),
            Arc::new(MutableRosterProvider::new(roster.clone())),
            None,
            customizer,
            Some(runtime.mob_handle().definition().clone()),
        ));
        PersistentBootBeforeActivation {
            runtime,
            identity_runtime,
            context,
            roster,
        }
    }

    async fn commit_restart_member_turn(
        identity_runtime: &crate::identity_first::IdentityRuntime,
        prompt: &str,
    ) -> meerkat_core::types::SessionId {
        let identity =
            crate::identity_first::AgentIdentity::parse(RESTART_MEMBER).expect("identity");
        identity_runtime
            .send_awaiting_commit(
                &identity,
                &meerkat_core::ContentInput::Text(prompt.to_string()),
            )
            .await
            .expect("complete member turn");
        identity_runtime
            .status(&identity)
            .await
            .expect("member status")
            .session_id
            .expect("member session")
    }

    /// How the first boot leaves the member before the restart.
    #[derive(Clone, Copy)]
    enum RestartShape {
        /// Live at shutdown: the restore resumes it (the Resume route).
        Live,
        /// Retired on the mob plane (session archived, snapshot intact): the
        /// restore revives the archived session (the Revivable route).
        Retired,
    }

    /// The reported bug end to end: a gateway-shaped restart against the
    /// same durable store revives the member through the restore route while
    /// the console forwarder already runs, and the revived actor's first run
    /// still reaches the console timeline from `run_started` (seq 1) and
    /// `turn_started` (seq 2), exactly once.
    ///
    /// The real forwarder races the restore here, so this asserts only what
    /// holds under every legal interleaving: whenever the forwarder's
    /// subscription lands (a backoff retry, or a machine-change pass), it
    /// replays the revived actor's retained events from its first, so the
    /// head arrives exactly once. The late-attach schedule is fixed
    /// deterministically by
    /// `a_restored_members_first_run_reaches_the_console_after_its_wake`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn console_timeline_carries_a_revived_members_first_run_after_restart() {
        console_timeline_after_restart("console-replay-restart", RestartShape::Live).await;
    }

    /// Same, for a member the restore revives from its archived session.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn console_timeline_carries_an_archived_members_first_run_after_restart() {
        console_timeline_after_restart("console-replay-restart-archived", RestartShape::Retired)
            .await;
    }

    /// The state directory contract (`crate::state_dir_claim`): after a
    /// clean shutdown, a successor in the same process composes the
    /// directory and serves a turn while the predecessor's handles are still
    /// alive. They keep Core's shared execution custody until they drop, and
    /// the custody probe attributes that lock to this process
    /// (`crate::native_startup`).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_same_process_successor_composes_while_the_shut_down_predecessor_is_alive() {
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_id = "same-process-successor";
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");
        let (first, first_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        let session_id = commit_restart_member_turn(&first_identity, "before restart").await;
        first.shutdown().await;

        let (second, second_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        assert_eq!(
            commit_restart_member_turn(&second_identity, "after restart").await,
            session_id,
            "the successor resumed the same session"
        );
        second.shutdown().await;
        drop((first, first_identity));
    }

    /// The tool the bootstrap-composed host's customizer declares.
    const BOOTSTRAP_CUSTOMIZER_TOOL: &str = "bootstrap_lookup";

    /// The host's tools for one build: [`BOOTSTRAP_CUSTOMIZER_TOOL`].
    struct BootstrapCustomizerTools;

    #[async_trait::async_trait]
    impl meerkat_core::AgentToolDispatcher for BootstrapCustomizerTools {
        fn tools(&self) -> Arc<[Arc<meerkat_core::types::ToolDef>]> {
            vec![Arc::new(meerkat_core::types::ToolDef {
                audience: Default::default(),
                name: BOOTSTRAP_CUSTOMIZER_TOOL.into(),
                description: "Look up the host record.".to_string(),
                input_schema: serde_json::json!({"type": "object"}),
                provenance: None,
            })]
            .into()
        }

        async fn dispatch(
            &self,
            call: meerkat_core::types::ToolCallView<'_>,
        ) -> Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError> {
            Ok(meerkat_core::ToolResult {
                host_metadata: Default::default(),
                tool_use_id: call.id.to_string(),
                content: vec![],
                is_error: false,
                settlement_failures: Vec::new(),
            }
            .into())
        }
    }

    /// A host customizer that declares [`BOOTSTRAP_CUSTOMIZER_TOOL`] and
    /// counts its builds.
    #[derive(Default)]
    struct BootstrapToolCustomizer {
        builds: std::sync::atomic::AtomicUsize,
    }

    #[async_trait::async_trait]
    impl crate::identity_first::AgentCustomizer for BootstrapToolCustomizer {
        async fn customize_build(
            &self,
            _context: &crate::identity_first::AgentBuildContext,
            _spec: &crate::identity_first::DurableAgentSpec,
            draft: &mut crate::identity_first::AgentBuildDraft,
        ) -> Result<(), crate::identity_first::CustomizerError> {
            self.builds.fetch_add(1, Ordering::SeqCst);
            draft.local_external_tools = crate::identity_first::LocalExternalToolOverlay::new(
                Arc::new(BootstrapCustomizerTools),
            );
            Ok(())
        }
    }

    /// A runtime composed with `UnifiedRuntime::bootstrap`, whose identity
    /// context carries the host's customizer, prepares a restored member's
    /// first wake as the builder's and the gateways' runtimes do. After a
    /// clean restart the member is Dormant and no `customize_build` ran; the
    /// first turn wakes it, the wake makes exactly one `customize_build`, and
    /// the built member carries the customizer's tool. RED on the base: the
    /// bootstrap installed no build preparer, so the wake built the member
    /// without `customize_build` (zero preparations) and without the tool.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_bootstrap_composed_runtime_prepares_a_restored_members_first_wake() {
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_id = "bootstrap-customizer-restart";
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");
        let boot = boot_persistent_before_activation_with_client(
            mob_id,
            &mob_path,
            &state_root,
            Arc::new(meerkat_client::TestClient::default()),
            Some(Arc::new(BootstrapToolCustomizer::default())),
            None,
        )
        .await;
        let first_identity = boot.identity_runtime.clone();
        let first = boot.activate().await;
        let session_id = commit_restart_member_turn(&first_identity, "before restart").await;
        first.shutdown().await;

        let customizer = Arc::new(BootstrapToolCustomizer::default());
        let boot = boot_persistent_before_activation_with_client(
            mob_id,
            &mob_path,
            &state_root,
            Arc::new(meerkat_client::TestClient::default()),
            Some(customizer.clone()),
            None,
        )
        .await;
        let identity_runtime = boot.identity_runtime.clone();
        let runtime = boot.activate().await;
        let handle = runtime.mob_handle();
        let member = restart_member_entry(&handle).await.agent_identity;
        assert!(
            handle.member_unmaterialized(&member),
            "the restart leaves the member Dormant"
        );
        assert_eq!(
            customizer.builds.load(Ordering::SeqCst),
            0,
            "the restart builds no member, so no customize_build runs"
        );

        assert_eq!(
            commit_restart_member_turn(&identity_runtime, "after restart").await,
            session_id,
            "the wake resumed the member's session"
        );
        assert_eq!(
            customizer.builds.load(Ordering::SeqCst),
            1,
            "the first wake prepared the member's build once"
        );
        let tools = crate::mob_handle_runtime::resolved_tools_for_session(
            runtime.mob_runtime().session_service(),
            RESTART_MEMBER,
            session_id,
        )
        .await
        .expect("the woken member's resolved tools")
        .tools;
        assert!(
            tools.iter().any(|tool| tool == BOOTSTRAP_CUSTOMIZER_TOOL),
            "the woken member's build carries the customizer's tool: {tools:?}"
        );
        runtime.shutdown().await;
        drop((first, first_identity));
    }

    /// The customizer a bootstrap spec declares is the composition's: an
    /// identity context that carries another one is refused at the identity
    /// bootstrap. The context is installed by then, but its identity runtime
    /// gets no customizer, no customizer tool registry and no build
    /// preparer, and the runtime shuts down.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_bootstrap_spec_declared_customizer_refuses_a_context_carrying_another() {
        let temp = tempfile::tempdir().expect("temp dir");
        let PersistentBootBeforeActivation {
            mut runtime,
            identity_runtime,
            context,
            roster,
        } = boot_persistent_before_activation_with_client(
            "declared-customizer-conflict",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
            Arc::new(meerkat_client::TestClient::default()),
            Some(Arc::new(BootstrapToolCustomizer::default())),
            Some(Arc::new(BootstrapToolCustomizer::default())),
        )
        .await;
        let refused = runtime
            .install_and_bootstrap_identity_first_context(context, &roster)
            .await;
        assert!(
            matches!(
                &refused,
                Err(crate::identity_first::IdentityRuntimeError::Internal(message))
                    if message.starts_with("conflicting agent customizers")
            ),
            "{refused:?}"
        );
        assert!(
            identity_runtime
                .installed_agent_customizer()
                .await
                .is_none(),
            "the refusal installed no customizer"
        );
        assert!(
            identity_runtime
                .installed_customizer_tool_registry()
                .await
                .is_none(),
            "the refusal installed no customizer tool registry"
        );
        assert!(
            identity_runtime.member_build_preparer().is_none(),
            "the refusal bound no build preparer"
        );
    }

    /// A runtime whose spec declares an agent customizer holds the identity
    /// members its mob builds until an identity bootstrap publishes their
    /// tools, so activating it without an identity context is refused
    /// (`InvalidConfig`) instead of leaving them held for good.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_declaring_runtime_refuses_activation_without_an_identity_context() {
        let temp = tempfile::tempdir().expect("temp dir");
        let PersistentBootBeforeActivation { mut runtime, .. } =
            boot_persistent_before_activation_with_client(
                "declared-customizer-no-identity",
                &temp.path().join("mob.sqlite3"),
                &temp.path().join("state"),
                Arc::new(meerkat_client::TestClient::default()),
                None,
                Some(Arc::new(BootstrapToolCustomizer::default())),
            )
            .await;
        let refused = runtime.activate_without_identity_context().await;
        assert!(
            matches!(
                &refused,
                Err(MobRuntimeError::InvalidConfig(message))
                    if message.contains("MobBootstrapSpec::with_agent_customizer")
            ),
            "{refused:?}"
        );
        runtime.shutdown().await;
    }

    /// `MobRuntime::bootstrap` cannot wire a declared agent customizer (only
    /// `UnifiedRuntime::bootstrap` and its family do), so it refuses a spec
    /// that declares one instead of ignoring the declaration.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn mob_runtime_bootstrap_refuses_a_spec_declaring_an_agent_customizer() {
        let temp = tempfile::tempdir().expect("temp dir");
        let state_root = temp.path().join("state");
        std::fs::create_dir_all(&state_root).expect("state root");
        let definition = meerkat_mob::MobDefinition::from_toml(
            "[mob]\nid = \"declared-customizer-mob-runtime\"\n",
        )
        .expect("mob definition");
        let (storage, provenance) = crate::mob_composition_manifest::persistent_mob_storage(
            temp.path().join("mob.sqlite3"),
        )
        .expect("open persistent mob storage");
        let spec = MobBootstrapSpec::persistent(definition, storage, provenance, state_root, 16)
            .await
            .expect("compose persistent Meta stores")
            .with_agent_customizer(Arc::new(BootstrapToolCustomizer::default()));
        let refused = MobRuntime::bootstrap(spec).await.err();
        assert!(
            matches!(
                &refused,
                Some(MobRuntimeError::InvalidConfig(message))
                    if message.contains("MobBootstrapSpec::with_agent_customizer")
            ),
            "{refused:?}"
        );
    }

    /// Boot twice against one durable store; the second boot's runtime has
    /// its own event ingress stopped (so a test drives the health monitor)
    /// and is activated. The restart seats the member Dormant: a fresh
    /// process materializes no member that owes no recovery work, and the
    /// member's next delivery wakes it (Core's lazy member residency,
    /// meerkat-mob `runtime/boot_plan.rs`). Core reports it active all the
    /// same, but no actor of it exists until it is woken. Returns the
    /// runtime's completion ledger, which its installed completion drain
    /// shares.
    async fn health_restart(
        mob_id: &str,
        temp: &tempfile::TempDir,
    ) -> (
        UnifiedRuntime,
        Arc<crate::identity_first::IdentityRuntime>,
        Arc<HealthCompletionLedger>,
        crate::identity_first::AgentIdentity,
    ) {
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");
        let (first, first_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        commit_restart_member_turn(&first_identity, "before restart").await;
        first.shutdown().await;

        let boot = boot_persistent_before_activation(mob_id, &mob_path, &state_root).await;
        // The runtime's own forwarder and health monitor stop; the test
        // drives the monitor.
        let _ingress = boot.runtime.install_test_event_ingress().await;
        let identity_runtime = boot.identity_runtime.clone();
        let runtime = boot.activate().await;
        let ledger = Arc::clone(&runtime.default_mob().identity_completion_ledger);
        let identity =
            crate::identity_first::AgentIdentity::parse(RESTART_MEMBER).expect("identity");
        assert_eq!(
            identity_runtime
                .status(&identity)
                .await
                .expect("status")
                .state,
            crate::identity_first::IdentityLifecycleState::Active,
            "Core reports the restored member active"
        );
        (runtime, identity_runtime, ledger, identity)
    }

    /// Drain the monitor's streams for the rest of the test, crediting
    /// completions exactly as the monitor does.
    fn drive_health_streams(
        mut streams: SelectAll<TaggedAgentEventStream>,
        slot: Arc<std::sync::RwLock<Option<Arc<crate::identity_first::IdentityRuntime>>>>,
        ledger: Arc<HealthCompletionLedger>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            while let Some(forwarded) = streams.next().await {
                if let ForwardedAgentEvent::Event(event, _) = forwarded {
                    let (_, _, _, envelope, durable_identity, epoch) = *event;
                    let _credited = record_identity_turn_completion(
                        &slot,
                        &ledger,
                        durable_identity.as_deref(),
                        epoch,
                        &envelope,
                    )
                    .await;
                }
            }
        })
    }

    /// A drain that credits nothing, so only the monitor can count a turn.
    struct NoPendingCompletions;

    #[async_trait::async_trait]
    impl crate::identity_first::runtime::PendingCompletionDrain for NoPendingCompletions {
        async fn drain(
            &self,
            _session_id: &meerkat_core::types::SessionId,
        ) -> crate::identity_first::runtime::PendingRunTerminals {
            crate::identity_first::runtime::PendingRunTerminals::default()
        }
    }

    /// Activation installs the completion drain before the binding observer,
    /// so the health monitor's first binding-woken attach may already replay.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_completion_drain_is_installed_before_the_binding_observer() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime, _ledger, _identity) =
            health_restart("identity-health-drain-order", &temp).await;
        assert!(identity_runtime.has_pending_completion_drain());
        assert!(
            identity_runtime.binding_observer_installed_after_drain(),
            "the binding observer saw the drain installed"
        );
        runtime.shutdown().await;
    }

    /// A drain that reports one failed run once armed.
    struct FailingOnceDrain {
        armed: std::sync::atomic::AtomicBool,
        calls: tokio::sync::watch::Sender<u64>,
    }

    #[async_trait::async_trait]
    impl crate::identity_first::runtime::PendingCompletionDrain for FailingOnceDrain {
        async fn drain(
            &self,
            _session_id: &meerkat_core::types::SessionId,
        ) -> crate::identity_first::runtime::PendingRunTerminals {
            self.calls.send_modify(|calls| *calls += 1);
            crate::identity_first::runtime::PendingRunTerminals {
                completed: 0,
                failed: u64::from(self.armed.swap(false, std::sync::atomic::Ordering::AcqRel)),
            }
        }
    }

    /// K4: a failed run the drain consumes is recorded, so a failure-aware
    /// completion wait ends typed instead of running to its deadline.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_drained_failed_run_ends_a_completion_wait_typed() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime, _ledger, identity) =
            health_restart("identity-health-drained-failure", &temp).await;
        let (calls, mut observed) = tokio::sync::watch::channel(0_u64);
        let drain = Arc::new(FailingOnceDrain {
            armed: std::sync::atomic::AtomicBool::new(false),
            calls,
        });
        identity_runtime.install_pending_completion_drain(drain.clone());
        let baseline = identity_runtime.completion_cursor(&identity).await;
        let calls_before_wait = *observed.borrow_and_update();
        let wait = {
            let identity_runtime = identity_runtime.clone();
            let identity = identity.clone();
            tokio::spawn(async move {
                identity_runtime
                    .await_completion(&identity, Some(baseline), Duration::from_secs(10))
                    .await
            })
        };
        // The wait drained twice (before its failure baseline, then its first
        // read), so the baseline is taken.
        observed
            .wait_for(|calls| *calls >= calls_before_wait + 2)
            .await
            .expect("drain calls observed");
        drain
            .armed
            .store(true, std::sync::atomic::Ordering::Release);
        identity_runtime.completion_cursor(&identity).await;
        let outcome = tokio::time::timeout(Duration::from_secs(5), wait)
            .await
            .expect("the wait ends promptly")
            .expect("wait task");
        assert!(
            matches!(outcome, crate::identity_first::CompletionWait::RunFailed(_)),
            "{outcome:?}"
        );
        runtime.shutdown().await;
    }

    #[test]
    fn health_completion_ledger_claims_each_sequence_once_per_space() {
        use meerkat_core::comms::{SessionEventCursor, SessionEventEpoch};
        let ledger = HealthCompletionLedger::default();
        let session = meerkat_core::types::SessionId::new();
        let space_epoch = SessionEventEpoch::new();
        let space = Some(space_epoch);
        assert_eq!(ledger.resume_cursor(&session), SessionEventCursor::Earliest);
        assert!(
            !ledger.claim(&session, space, 0),
            "gap markers are never claimed"
        );
        assert!(ledger.claim(&session, space, 1));
        assert!(ledger.claim(&session, space, 3));
        assert!(!ledger.claim(&session, space, 2), "below the high-water");
        assert!(!ledger.claim(&session, space, 3), "claimed once");
        assert_eq!(
            ledger.resume_cursor(&session),
            SessionEventCursor::After {
                epoch: space_epoch,
                seq: 3,
            }
        );
        // A new sequence space (a placed member's host restart) starts its
        // own high-water instead of refusing its first sequences, and becomes
        // the space the drain resumes in.
        let restarted_epoch = SessionEventEpoch::new();
        let restarted = Some(restarted_epoch);
        assert!(ledger.claim(&session, restarted, 1));
        assert!(!ledger.claim(&session, restarted, 1));
        assert_eq!(
            ledger.resume_cursor(&session),
            SessionEventCursor::After {
                epoch: restarted_epoch,
                seq: 1,
            }
        );
        // A late stream of the older space re-attaching claims nothing it
        // already credited, and does not move the drain back to that space.
        assert!(
            !ledger.claim(&session, space, 3),
            "credited in its own space"
        );
        assert!(!ledger.claim(&session, space, 1));
        assert!(
            ledger.claim(&session, space, 4),
            "only past its own high-water"
        );
        assert_eq!(
            ledger.resume_cursor(&session),
            SessionEventCursor::After {
                epoch: restarted_epoch,
                seq: 1,
            }
        );
    }

    /// The drain (under a cursor read) and the monitor's replaying stream
    /// race over the same events while turns complete and cursor reads
    /// keep draining: every turn is credited exactly once, and no read ever
    /// runs ahead of the turns that actually completed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn identity_health_drain_and_monitor_race_credits_each_turn_once() {
        const TURNS: u64 = 4;
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime, ledger, identity) =
            health_restart("identity-health-race", &temp).await;
        // The restart left the member Dormant (meerkat-mob
        // `runtime/boot_plan.rs`: a fresh process materializes no member
        // without recovery work), so no actor exists for the monitor to
        // attach to. Wake it, as the revived actor this race needs.
        identity_runtime
            .materialize(&identity)
            .await
            .expect("wake the restored member");
        let slot = Arc::new(std::sync::RwLock::new(Some(identity_runtime.clone())));
        let handle = runtime.mob_handle();
        let mut tracked = AttachedStreams::default();
        let mut failures = HashMap::new();
        let mut streams = SelectAll::new();
        Box::pin(reconcile_agent_event_streams(
            &handle,
            &None,
            &mut tracked,
            &mut failures,
            &mut streams,
            Some(&identity_plane_of(&handle, &slot)),
        ))
        .await;
        assert!(!tracked.current.is_empty(), "the monitor attached");
        let before = identity_runtime.completion_cursor(&identity).await;
        let monitor = drive_health_streams(streams, Arc::clone(&slot), Arc::clone(&ledger));
        let committed = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let reader = {
            let identity_runtime = identity_runtime.clone();
            let identity = identity.clone();
            let committed = Arc::clone(&committed);
            tokio::spawn(async move {
                let mut last = before;
                loop {
                    let cursor = identity_runtime.completion_cursor(&identity).await;
                    assert!(cursor >= last, "the cursor never rewinds");
                    // Turns run one at a time, so at most one completed turn
                    // is not yet counted in `committed`.
                    let done = committed.load(std::sync::atomic::Ordering::Acquire);
                    assert!(
                        cursor <= (0..=done).fold(before, |cursor, _| cursor.advanced()),
                        "a read never runs ahead of completed turns"
                    );
                    last = cursor;
                    tokio::task::yield_now().await;
                }
            })
        };
        for turn in 0..TURNS {
            commit_restart_member_turn(&identity_runtime, &format!("race turn {turn}")).await;
            committed.fetch_add(1, std::sync::atomic::Ordering::Release);
        }
        let expected = (0..TURNS).fold(before, |cursor, _| cursor.advanced());
        identity_runtime
            .wait_for_completion(
                &identity,
                (0..TURNS - 1).fold(before, |cursor, _| cursor.advanced()),
                Duration::from_secs(10),
            )
            .await
            .expect("the last turn is credited");
        assert_eq!(
            identity_runtime.completion_cursor(&identity).await,
            expected,
            "each turn credited exactly once"
        );
        reader.abort();
        assert!(
            reader.await.err().is_some_and(|error| error.is_cancelled()),
            "the reader's invariants held"
        );
        monitor.abort();
        runtime.shutdown().await;
    }

    /// A Core fence rotation re-keys the member's binding: the monitor cuts
    /// its previous stream off and opens a new one, which replays the actor's
    /// retained events. The replay credits nothing twice, and the
    /// next turn is counted once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn identity_health_fence_rotation_replay_credits_nothing_twice() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime, ledger, identity) =
            health_restart("identity-health-rotation", &temp).await;
        commit_restart_member_turn(&identity_runtime, "before rotation").await;
        let slot = Arc::new(std::sync::RwLock::new(Some(identity_runtime.clone())));
        let handle = runtime.mob_handle();
        let mut tracked = AttachedStreams::default();
        let mut failures = HashMap::new();
        let mut streams = SelectAll::new();
        Box::pin(reconcile_agent_event_streams(
            &handle,
            &None,
            &mut tracked,
            &mut failures,
            &mut streams,
            Some(&identity_plane_of(&handle, &slot)),
        ))
        .await;
        let (key, attachment) = tracked
            .current
            .drain()
            .next()
            .expect("the monitor attached");
        // The same stream under the member's previous Core fence: the pass
        // sees the binding re-keyed (a fence rotation).
        let mut previous = key.clone();
        previous.fence_token = FenceToken::new(key.fence_token.get() + 1_000);
        tracked.current.insert(previous, attachment);
        Box::pin(reconcile_agent_event_streams(
            &handle,
            &None,
            &mut tracked,
            &mut failures,
            &mut streams,
            Some(&identity_plane_of(&handle, &slot)),
        ))
        .await;
        assert!(
            tracked.current.contains_key(&key),
            "a new stream serves the rotated fence"
        );

        let baseline = identity_runtime.completion_cursor(&identity).await;
        let monitor = drive_health_streams(streams, Arc::clone(&slot), Arc::clone(&ledger));
        assert!(
            identity_runtime
                .wait_for_completion(&identity, baseline, Duration::from_millis(300))
                .await
                .is_err(),
            "neither the cut-off stream nor the new stream's replay credits a turn again"
        );
        commit_restart_member_turn(&identity_runtime, "after rotation").await;
        let completed = identity_runtime
            .wait_for_completion(&identity, baseline, Duration::from_secs(5))
            .await
            .expect("the next turn completes the wait");
        assert_eq!(completed, baseline.advanced(), "counted exactly once");

        monitor.abort();
        runtime.shutdown().await;
    }

    /// The identity health monitor's window (the Meta operator-method
    /// seed-turn timeouts), and the late-replay over-count it must not
    /// cause. A turn runs and completes while the monitor is not attached.
    /// It is credited before the next completion-cursor read (credit before
    /// read, replayed from meerkat's retained session events), so a baseline
    /// taken now already includes it. The monitor attaching later replays
    /// the same events and credits nothing twice; a wait on that baseline is
    /// satisfied only by a newer turn, counted exactly once whether the
    /// monitor's stream or a cursor read's drain claims it first.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn identity_health_credits_a_window_turn_before_any_later_baseline() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime, ledger, identity) =
            health_restart("identity-health-window", &temp).await;

        let before = identity_runtime.completion_cursor(&identity).await;
        // The window: a turn runs and completes with no monitor attached.
        commit_restart_member_turn(&identity_runtime, "in the window").await;
        let baseline = identity_runtime.completion_cursor(&identity).await;
        assert_eq!(
            baseline,
            before.advanced(),
            "the read credited the window turn first, exactly once"
        );

        // The monitor attaches now and replays the actor's retained events.
        let slot = Arc::new(std::sync::RwLock::new(Some(identity_runtime.clone())));
        let handle = runtime.mob_handle();
        let mut tracked = AttachedStreams::default();
        let mut failures = HashMap::new();
        let mut streams = SelectAll::new();
        Box::pin(reconcile_agent_event_streams(
            &handle,
            &None,
            &mut tracked,
            &mut failures,
            &mut streams,
            Some(&identity_plane_of(&handle, &slot)),
        ))
        .await;
        assert!(!tracked.current.is_empty(), "the monitor attached");
        let monitor = drive_health_streams(streams, Arc::clone(&slot), Arc::clone(&ledger));
        assert!(
            identity_runtime
                .wait_for_completion(&identity, baseline, Duration::from_millis(300))
                .await
                .is_err(),
            "the replayed window turn is not credited twice, and never satisfies a newer baseline"
        );

        // A newer turn is counted once.
        commit_restart_member_turn(&identity_runtime, "after the attach").await;
        let completed = identity_runtime
            .wait_for_completion(&identity, baseline, Duration::from_secs(5))
            .await
            .expect("the newer turn completes the wait");
        assert_eq!(completed, baseline.advanced(), "counted exactly once");
        assert_eq!(
            identity_runtime.completion_cursor(&identity).await,
            baseline.advanced(),
            "the monitor's replay and the drain never both credit it"
        );

        monitor.abort();
        runtime.shutdown().await;
    }

    /// The wiring: the real health monitor loop (its `ReconcileCadence`),
    /// not a hand-driven reconcile, attaches a member because its lease wake
    /// fired. The monitor starts with no identity authority installed, so its
    /// first passes skip the member; installing the authority and its lease
    /// observer is the only wake, far inside the 30 s safety tick. The
    /// completion drain is replaced by one that credits nothing, so only the
    /// attached monitor can count the turn.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_health_monitor_attaches_on_the_binding_wake() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime, ledger, identity) =
            health_restart("identity-health-wake", &temp).await;
        identity_runtime.install_pending_completion_drain(Arc::new(NoPendingCompletions));

        let slot = Arc::new(std::sync::RwLock::new(None));
        let (lease_wake, binding_changes) = tokio::sync::watch::channel(0_u64);
        let monitor = tokio::spawn(run_identity_stream_health_monitor(
            runtime.mob_handle(),
            None,
            identity_plane_of(&runtime.mob_handle(), &slot),
            ledger,
            binding_changes,
        ));
        let baseline = identity_runtime.completion_cursor(&identity).await;
        // With no authority the monitor cannot attach.
        tokio::task::yield_now().await;

        *slot
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(identity_runtime.clone());
        identity_runtime.install_member_binding_observer(lease_wake);
        commit_restart_member_turn(&identity_runtime, "after the wake").await;
        identity_runtime
            .wait_for_completion(&identity, baseline, Duration::from_secs(10))
            .await
            .expect("the lease wake attached the monitor, well inside the safety tick");

        monitor.abort();
        runtime.shutdown().await;
    }

    /// The event ids and types the agent memory observer hands its sinks.
    #[derive(Default)]
    struct RecordingMemberEvents(std::sync::Mutex<Vec<(&'static str, uuid::Uuid)>>);

    impl crate::memory::taint::MemberAgentEventSink for RecordingMemberEvents {
        fn observe(
            &self,
            _identity: &str,
            envelope: &meerkat_core::event::EventEnvelope<AgentEvent>,
        ) {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((
                    meerkat_core::event::agent_event_type(&envelope.payload),
                    envelope.event_id,
                ));
        }
    }

    /// The agent memory observer reads a run that ended before it subscribed:
    /// the restart seats the member Dormant (meerkat-mob
    /// `runtime/boot_plan.rs`: a fresh process materializes no member without
    /// recovery work), a delivery wakes it and its run commits, and only then
    /// does the observer start. Its subscription replays the woken actor's
    /// events from the first, so the memory sinks see the run from
    /// `run_started` to `run_completed`, each event once. RED on the base:
    /// the observer subscribed from the live position, after the run, and its
    /// sinks never saw it. (The scripted observer rows in `memory::taint`
    /// pin the dormant skip.)
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_memory_observer_reads_a_woken_members_first_run_once() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime, _ledger, _identity) =
            health_restart("memory-observer-wake", &temp).await;
        let handle = runtime.mob_handle();
        let member = restart_member_entry(&handle).await.agent_identity;
        assert!(
            handle.member_unmaterialized(&member),
            "the restart seated the member Dormant"
        );
        commit_restart_member_turn(&identity_runtime, "after the wake").await;
        let sink = Arc::new(RecordingMemberEvents::default());
        let observer = crate::memory::taint::spawn_member_event_observer(
            handle.clone(),
            vec![Arc::clone(&sink) as Arc<dyn crate::memory::taint::MemberAgentEventSink>],
        );
        let types = || -> Vec<&'static str> {
            sink.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .iter()
                .map(|(kind, _)| *kind)
                .collect()
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !types().contains(&"run_completed") {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the memory sinks see the woken run: {:?}",
                types()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // Anything handed over twice would land behind the terminal.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let seen = types();
        let started = seen
            .iter()
            .position(|kind| *kind == "run_started")
            .unwrap_or_else(|| panic!("the woken run's start reaches the sinks: {seen:?}"));
        let completed = seen
            .iter()
            .position(|kind| *kind == "run_completed")
            .unwrap_or_else(|| panic!("the woken run's end reaches the sinks: {seen:?}"));
        assert!(started < completed, "{seen:?}");
        assert_eq!(
            seen.iter().filter(|kind| **kind == "run_started").count(),
            1,
            "{seen:?}"
        );
        let ids: Vec<uuid::Uuid> = sink
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(_, id)| *id)
            .collect();
        let distinct: HashSet<&uuid::Uuid> = ids.iter().collect();
        assert_eq!(distinct.len(), ids.len(), "each event once: {seen:?}");

        observer.abort_and_join().await;
        runtime.shutdown().await;
    }

    /// The controller selection [`PinnableTestClient`] reports: the restart
    /// member's model on its provider.
    fn restart_member_controller() -> meerkat_core::ControllerModelSelection {
        meerkat_core::ControllerModelSelection::new(
            meerkat_core::SessionLlmIdentity {
                model: "gpt-5.5".into(),
                provider: meerkat_core::Provider::OpenAI,
                self_hosted_server_id: None,
                provider_params: None,
                auth_binding: None,
            },
            serde_json::from_value(
                json!({"realm": "meta-restart", "account": "restart-controller"}),
            )
            .expect("nonsecret identity of the fixture transport"),
            "restart-profile".into(),
            "restart-transport".into(),
        )
    }

    /// The test client, reporting [`restart_member_controller`] as its
    /// controller selection: a member built on it pins that controller, as a
    /// governed member's selection owner does.
    #[derive(Default)]
    struct PinnableTestClient(meerkat_client::TestClient);

    #[async_trait::async_trait]
    impl meerkat_client::LlmClient for PinnableTestClient {
        fn controller_model_selection(&self) -> Option<meerkat_core::ControllerModelSelection> {
            Some(restart_member_controller())
        }

        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            meerkat_client::LlmClient::project_replay_messages(&self.0, messages)
        }

        fn stream<'a>(
            &'a self,
            request: &'a meerkat_client::LlmRequest,
        ) -> meerkat_client::types::LlmStream<'a> {
            meerkat_client::LlmClient::stream(&self.0, request)
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_client::LlmClient::provider(&self.0)
        }

        async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
            meerkat_client::LlmClient::health_check(&self.0).await
        }
    }

    /// The session and the controller one bind was handed.
    type HandedBind = (
        meerkat_core::types::SessionId,
        meerkat_core::ControllerModelSelection,
    );

    /// The trusted host's binder of the rows below: it records what each bind
    /// is handed and refuses, so nothing is submitted.
    #[derive(Default)]
    struct RecordingRefusingBinder {
        handed: std::sync::Mutex<Vec<HandedBind>>,
    }

    const BIND_REFUSED: &str = "the host binds nothing in this row";

    #[async_trait::async_trait]
    impl crate::identity_first::GovernedInputBinder for RecordingRefusingBinder {
        async fn try_bind(
            &self,
            context: &crate::identity_first::GovernedBindContext,
            _input: meerkat_runtime::Input,
        ) -> Result<
            crate::identity_first::BoundGovernedInput,
            crate::identity_first::GovernedBindError,
        > {
            self.handed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((
                    context.session_id.clone(),
                    context.controller.selection().clone(),
                ));
            Err(crate::identity_first::GovernedBindRefusal::denied(BIND_REFUSED).into())
        }

        fn retain_unresolved(
            &self,
            _settlement: Box<dyn crate::identity_first::GovernedSettlement>,
            _detail: &str,
        ) {
        }
    }

    /// One persistent boot whose members are built on [`PinnableTestClient`].
    async fn boot_pinnable(
        mob_id: &str,
        mob_path: &std::path::Path,
        state_root: &std::path::Path,
    ) -> (UnifiedRuntime, Arc<crate::identity_first::IdentityRuntime>) {
        let boot = boot_persistent_before_activation_with_client(
            mob_id,
            mob_path,
            state_root,
            Arc::new(PinnableTestClient::default()),
            None,
            None,
        )
        .await;
        let identity_runtime = boot.identity_runtime.clone();
        (boot.activate().await, identity_runtime)
    }

    /// The restart member's session, as its identity status names it.
    async fn restart_member_session(
        identity_runtime: &crate::identity_first::IdentityRuntime,
    ) -> meerkat_core::types::SessionId {
        let identity =
            crate::identity_first::AgentIdentity::parse(RESTART_MEMBER).expect("identity");
        identity_runtime
            .status(&identity)
            .await
            .expect("status")
            .session_id
            .expect("the member's session")
    }

    /// One governed input to the restart member, which Core holds Dormant
    /// (`shape` says how), through the host's internal door when `internal`
    /// and the external door otherwise: it wakes the member through Core's
    /// wake before its bind, and the host binder is handed the session the
    /// member's status named before the input and the woken actor's actual
    /// controller. Returns that session.
    async fn assert_a_governed_input_wakes_the_dormant_member(
        runtime: &UnifiedRuntime,
        identity_runtime: &Arc<crate::identity_first::IdentityRuntime>,
        shape: &str,
        internal: bool,
    ) -> meerkat_core::types::SessionId {
        use crate::identity_first::{GovernedInputError, IdentityRuntimeError};
        use meerkat_runtime::{Input, PromptInput};

        let handle = runtime.mob_handle();
        let member = restart_member_entry(&handle).await.agent_identity;
        assert!(
            handle.member_unmaterialized(&member),
            "{shape}: Core holds the member Dormant"
        );
        let identity =
            crate::identity_first::AgentIdentity::parse(RESTART_MEMBER).expect("identity");
        let session_id = restart_member_session(identity_runtime).await;

        let binder = Arc::new(RecordingRefusingBinder::default());
        let input = Input::Prompt(PromptInput::new("governed input", None));
        let sent = if internal {
            identity_runtime
                .dispatch_governed_with_turn_ticket(&identity, None, input, binder.clone())
                .await
        } else {
            identity_runtime
                .send_governed_with_turn_ticket(&identity, None, input, binder.clone())
                .await
        };
        assert!(
            matches!(
                &sent,
                Err(IdentityRuntimeError::GovernedInput(GovernedInputError::Refused(refusal)))
                    if refusal.detail == BIND_REFUSED
            ),
            "{shape}: the input reaches the host's bind: {sent:?}"
        );
        assert_eq!(
            binder
                .handed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .as_slice(),
            [(session_id.clone(), restart_member_controller())],
            "{shape}: the bind is handed the member's session and its woken actor's controller"
        );
        let mut changes = handle.machine_state_changes();
        tokio::time::timeout(Duration::from_secs(30), async {
            while handle.member_unmaterialized(&member) {
                changes
                    .changed()
                    .await
                    .expect("the mob's machine state stays published");
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{shape}: Core woke the member for the input"));
        session_id
    }

    /// Governed input to a fresh seat wakes it through Core's wake before its
    /// bind. The boot seats the roster identity Dormant with its session
    /// unborn and builds nothing; nothing wakes it before the input, which
    /// the host's internal door carries. The session the bind is handed is
    /// the one the seat named, and the wake created it. RED on the base at
    /// the first assert after the input: the input read the controller of the
    /// session's live actor, which a Dormant member does not have, and was
    /// refused `Unsupported("the member session has no live actor")` before
    /// any bind. Nothing woke the member, since Core's dispatch, which wakes a
    /// Dormant one, comes after the bind.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_governed_input_wakes_a_fresh_seat_before_its_bind() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime) = boot_pinnable(
            "governed-input-fresh-seat",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
        )
        .await;
        let handle = runtime.mob_handle();
        let seat_session = restart_member_session(&identity_runtime).await;
        assert!(
            handle.session_unborn(&seat_session),
            "the boot seated the member and created no session"
        );
        assert_eq!(
            assert_a_governed_input_wakes_the_dormant_member(
                &runtime,
                &identity_runtime,
                "fresh seat",
                true,
            )
            .await,
            seat_session
        );
        assert!(
            !handle.session_unborn(&seat_session),
            "the wake created the session the seat named"
        );
        assert_eq!(
            restart_member_session(&identity_runtime).await,
            seat_session,
            "the woken member is bound to the seat's session"
        );
        runtime.shutdown().await;
    }

    /// Governed input to a member a restart restored Dormant, on the session
    /// its committed turn created, wakes it through Core's wake before its
    /// bind; the host's external door carries it. RED on the base at the same
    /// assert, for the same reason.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_governed_input_wakes_a_member_restored_dormant_before_its_bind() {
        let mob_id = "governed-input-cold-reopen";
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");

        let (first, first_identity) = boot_pinnable(mob_id, &mob_path, &state_root).await;
        let session_id = commit_restart_member_turn(&first_identity, "before restart").await;
        first.shutdown().await;

        let (second, second_identity) = boot_pinnable(mob_id, &mob_path, &state_root).await;
        assert_eq!(
            assert_a_governed_input_wakes_the_dormant_member(
                &second,
                &second_identity,
                "cold reopen",
                false,
            )
            .await,
            session_id,
            "the restart restores the member on its session"
        );
        second.shutdown().await;
    }

    /// The trusted host's binder of the row below: it keeps the input each
    /// bind is handed and refuses, so nothing is submitted.
    #[derive(Default)]
    struct InputKeepingRefusingBinder {
        handed: std::sync::Mutex<Vec<meerkat_runtime::Input>>,
    }

    #[async_trait::async_trait]
    impl crate::identity_first::GovernedInputBinder for InputKeepingRefusingBinder {
        async fn try_bind(
            &self,
            _context: &crate::identity_first::GovernedBindContext,
            input: meerkat_runtime::Input,
        ) -> Result<
            crate::identity_first::BoundGovernedInput,
            crate::identity_first::GovernedBindError,
        > {
            self.handed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push(input);
            Err(crate::identity_first::GovernedBindRefusal::denied(BIND_REFUSED).into())
        }

        fn retain_unresolved(
            &self,
            _settlement: Box<dyn crate::identity_first::GovernedSettlement>,
            _detail: &str,
        ) {
        }
    }

    /// A governed Console send hands the host's binder a prompt a person
    /// waits on: a prompt of the operator origin whose own turn metadata
    /// says nothing of host work. That is what the runtime reads where it
    /// decides whether a turn may end by declaring no action: a turn that
    /// starts with such a prompt answers it in prose.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_governed_console_send_hands_its_binder_a_prompt_a_person_waits_on() {
        use crate::identity_first::{GovernedInputError, IdentityRuntimeError};

        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime) = boot_pinnable(
            "governed-console-send-prompt",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
        )
        .await;
        let identity =
            crate::identity_first::AgentIdentity::parse(RESTART_MEMBER).expect("identity");
        let accepted = crate::console_aggregator::ConsoleInteractionAccepted {
            interaction_id: "7f0f6c0e-4c55-4b62-9f4d-2a1f0e6f9b01".to_string(),
            identity: RESTART_MEMBER.to_string(),
            conversation_id: None,
            session_id: None,
            input_frame_id: "frame-governed-console-send".to_string(),
            cursor: crate::console_aggregator::ConsoleCursor::from_seq(1),
            status: crate::console_aggregator::ConsoleFrameStatus::Accepted,
        };

        let binder = Arc::new(InputKeepingRefusingBinder::default());
        let sent = identity_runtime
            .send_console_human_input_tracked(
                &identity,
                None,
                &meerkat_core::ContentInput::Text("a governed chat message".to_string()),
                meerkat_core::types::HandlingMode::Queue,
                &[],
                &accepted,
                &crate::console_aggregator::ConsoleHumanAttribution::default(),
                Some(binder.clone()),
            )
            .await;
        assert!(
            matches!(
                &sent,
                Err(IdentityRuntimeError::GovernedInput(GovernedInputError::Refused(refusal)))
                    if refusal.detail == BIND_REFUSED
            ),
            "the send reaches the host's bind: {sent:?}"
        );

        let handed = binder
            .handed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(handed.len(), 1, "one bind, one input: {handed:?}");
        let meerkat_runtime::Input::Prompt(prompt) = &handed[0] else {
            panic!("the governed Console send is a prompt: {handed:?}");
        };
        assert_eq!(
            prompt.header.source,
            meerkat_runtime::InputOrigin::Operator,
            "the prompt is of the operator origin"
        );
        let says_host_work = prompt
            .turn_metadata
            .as_ref()
            .and_then(|metadata| metadata.turn_tool_overlay.as_ref())
            .and_then(|overlay| {
                overlay
                    .dispatch_context
                    .get(meerkat_core::service::OPERATOR_PROMPT_IS_HOST_WORK_CONTEXT_KEY)
            });
        assert_eq!(
            says_host_work, None,
            "the prompt does not say it is host work: a person waits on it"
        );
        runtime.shutdown().await;
    }

    /// A host's own controller read of a fresh seat, through a mob session
    /// bridge it holds, wakes the member first, as a bridge that wraps this
    /// one without forwarding `wake_for_governed_input` reads it: the read
    /// comes before the dispatch that would wake it. RED on the base:
    /// `Unsupported("the member session has no live actor")`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_hosts_own_controller_read_wakes_a_fresh_seat() {
        use crate::identity_first::{MobSessionBridge, SessionBridge};

        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime) = boot_pinnable(
            "governed-controller-fresh-seat",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
        )
        .await;
        let handle = runtime.mob_handle();
        let member = restart_member_entry(&handle).await.agent_identity;
        assert!(
            handle.member_unmaterialized(&member),
            "Core holds the member Dormant"
        );
        let identity =
            crate::identity_first::AgentIdentity::parse(RESTART_MEMBER).expect("identity");
        let status = identity_runtime.status(&identity).await.expect("status");
        let bridge = MobSessionBridge::with_session_service(
            crate::gateway_wiring::identity_mob_handle(&runtime),
            runtime
                .mob_runtime()
                .session_service()
                .cloned()
                .expect("persistent runtime has a session service"),
        )
        .with_controller_pin_source(
            runtime
                .mob_runtime()
                .controller_pin_source()
                .expect("the persistent runtime records its session owner"),
        );
        let controller = bridge
            .governed_controller(
                &status.agent_runtime_id.expect("the member's runtime"),
                &status.session_id.expect("the member's session"),
            )
            .await
            .expect("the controller of the woken member");
        assert_eq!(controller.selection(), &restart_member_controller());
        runtime.shutdown().await;
    }

    /// The identity health monitor logs a member it fails to subscribe to,
    /// as the console forwarder does: a warning on the first failure, then
    /// debug while it keeps failing. Both were skipped for the monitor, so a
    /// member it could not watch, and whose turns it then could not count,
    /// left no trace until the stream repair.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_identity_health_monitor_logs_a_failed_subscription() {
        let mob_id = "identity-health-subscribe-log";
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime, _ledger, identity) = health_restart(mob_id, &temp).await;
        // The restart left the member Dormant (meerkat-mob
        // `runtime/boot_plan.rs`: a fresh process materializes no member
        // without recovery work), and a pass asks nothing for a member Core
        // holds unmaterialized while its mob runs. Wake it: the failed
        // subscription this row logs is one to a live member.
        identity_runtime
            .materialize(&identity)
            .await
            .expect("wake the restored member");
        let slot = Arc::new(std::sync::RwLock::new(Some(identity_runtime.clone())));
        let handle = runtime.mob_handle();
        let mut tracked = AttachedStreams::default();
        let mut failures = HashMap::new();
        let mut streams = SelectAll::new();
        *FAIL_MEMBER_EVENT_SUBSCRIPTIONS_OF_MOB
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(mob_id.to_string());
        // A second registered dispatch keeps the capture's interest in the
        // warning when another thread reached its callsite first.
        let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        let (_, log) =
            crate::test_diagnostics::capture_warnings(Box::pin(reconcile_agent_event_streams(
                &handle,
                &None,
                &mut tracked,
                &mut failures,
                &mut streams,
                Some(&identity_plane_of(&handle, &slot)),
            )))
            .await;
        *FAIL_MEMBER_EVENT_SUBSCRIPTIONS_OF_MOB
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        assert_eq!(
            (
                tracked.current.len(),
                failures.len(),
                log.matches("failed to subscribe; will retry with backoff")
                    .count(),
                log.contains("identity_health_monitor"),
            ),
            (0, 1, 1, true),
            "{log}"
        );
        runtime.shutdown().await;
    }

    async fn console_timeline_after_restart(mob_id: &str, shape: RestartShape) {
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");

        let (first, first_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        let session_id = commit_restart_member_turn(&first_identity, "before restart").await;
        if let RestartShape::Retired = shape {
            let handle = first.mob_handle();
            let members = handle.list_members().await;
            assert_eq!(members.len(), 1, "one durable member");
            let member = members[0].agent_identity.clone();
            handle
                .retire(member.clone())
                .await
                .expect("mob-plane retire archives the session");
            crate::test_wait::poll_until(
                "the mob-plane retire finalizes",
                crate::test_wait::STRUCTURAL_BACKSTOP,
                async || {
                    !handle
                        .list_members()
                        .await
                        .iter()
                        .any(|entry| entry.agent_identity == member && !entry.is_final)
                },
            )
            .await;
        }
        first.shutdown().await;

        let (second, second_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        let revived_session = commit_restart_member_turn(&second_identity, "after restart").await;
        assert_eq!(
            revived_session, session_id,
            "the restore resumed the same session"
        );

        let session_frames =
            async || -> Vec<crate::console_contracts::ConsoleIdentityEventEnvelope> {
                second
                    .drain_mob_agent_events()
                    .await
                    .expect("drain member events");
                second
                    .console_events()
                    .replay_all(None)
                    .await
                    .expect("console replay")
                    .into_iter()
                    .filter(|frame| frame.data.get("session_id") == Some(&json!(session_id)))
                    .collect()
            };
        let count_at = |frames: &[crate::console_contracts::ConsoleIdentityEventEnvelope],
                        event_type: &str,
                        seq: u64| {
            frames
                .iter()
                .filter(|frame| {
                    frame.event_type == event_type
                        && frame.data.get("source_sequence") == Some(&json!(seq))
                })
                .count()
        };
        crate::test_wait::poll_until(
            "the revived member's first run starts on the console timeline",
            crate::test_wait::STRUCTURAL_BACKSTOP,
            async || {
                let frames = session_frames().await;
                count_at(&frames, "run_started", 1) > 0 && count_at(&frames, "turn_started", 2) > 0
            },
        )
        .await;
        // The head arrives once, however the subscription raced the run.
        let frames = session_frames().await;
        assert_eq!(count_at(&frames, "run_started", 1), 1, "{frames:#?}");
        assert_eq!(count_at(&frames, "turn_started", 2), 1, "{frames:#?}");

        second.shutdown().await;
    }

    /// The console forwarder's own steps, driven by a test: the same
    /// reconcile pass and stream set the forwarder task runs, so a test can
    /// fix when the forwarder attaches relative to a member's runs.
    struct DrivenForwarder {
        tracked: AttachedStreams,
        subscribe_failures: HashMap<TrackedAgentEventStream, SubscribeBackoff>,
        streams: SelectAll<TaggedAgentEventStream>,
    }

    impl DrivenForwarder {
        fn new() -> Self {
            Self {
                tracked: AttachedStreams::default(),
                subscribe_failures: HashMap::new(),
                streams: SelectAll::new(),
            }
        }

        async fn reconcile(
            &mut self,
            handle: &MobHandle,
            agent_mob_mcp_state: &Option<Arc<meerkat_mob_mcp::MobMcpState>>,
        ) {
            Box::pin(reconcile_agent_event_streams(
                handle,
                agent_mob_mcp_state,
                &mut self.tracked,
                &mut self.subscribe_failures,
                &mut self.streams,
                None,
            ))
            .await;
        }

        async fn next(&mut self) -> ForwardedAgentEvent {
            tokio::time::timeout(crate::test_wait::STRUCTURAL_BACKSTOP, self.streams.next())
                .await
                .expect("the forwarder's streams yield")
                .expect("the forwarder holds a stream")
        }

        /// Forward events to the console until `terminals` run terminals
        /// went through, the way the forwarder task does. A close is handled
        /// as the task handles it: record it, then reconcile.
        async fn forward_terminals(
            &mut self,
            runtime: &UnifiedRuntime,
            ingress: &Sender<ForwardedMemberEvent>,
            terminals: usize,
        ) -> Vec<ForwarderStep> {
            let mut seen = 0;
            self.forward_until(runtime, ingress, |payload| {
                if matches!(
                    payload,
                    AgentEvent::RunCompleted { .. } | AgentEvent::RunFailed { .. }
                ) {
                    seen += 1;
                }
                seen == terminals
            })
            .await
        }

        /// Forward until an event for which `done` holds went through.
        async fn forward_until(
            &mut self,
            runtime: &UnifiedRuntime,
            ingress: &Sender<ForwardedMemberEvent>,
            mut done: impl FnMut(&AgentEvent) -> bool,
        ) -> Vec<ForwarderStep> {
            let handle = runtime.mob_handle();
            let mut steps = Vec::new();
            let mut finished = false;
            while !finished {
                match self.next().await {
                    ForwardedAgentEvent::Event(event, _) => {
                        let (source, source_fence_token, role, envelope, _, _) = *event;
                        finished = done(&envelope.payload);
                        steps.push(ForwarderStep::Event(Box::new(envelope.clone())));
                        ingress
                            .send(forwarded_member_event(AttributedEvent {
                                source,
                                source_fence_token,
                                role,
                                envelope,
                            }))
                            .await
                            .expect("console ingress open");
                        runtime
                            .drain_mob_agent_events()
                            .await
                            .expect("drain member events");
                    }
                    ForwardedAgentEvent::Abandoned {
                        key,
                        session_id,
                        generation,
                        ..
                    } => {
                        steps.push(ForwarderStep::Abandoned { generation });
                        ingress
                            .send(predecessor_stream_gap_event(&key, &session_id, generation))
                            .await
                            .expect("console ingress open");
                        runtime
                            .drain_mob_agent_events()
                            .await
                            .expect("drain member events");
                    }
                    ForwardedAgentEvent::Closed(key, generation) => {
                        let served = self.tracked.close(&key, generation);
                        if served {
                            self.subscribe_failures.remove(&key);
                        }
                        steps.push(ForwarderStep::Closed { generation, served });
                        self.reconcile(&handle, &None).await;
                    }
                }
            }
            steps
        }
    }

    #[derive(Debug)]
    enum ForwarderStep {
        Event(Box<meerkat_core::event::EventEnvelope<AgentEvent>>),
        Closed { generation: u64, served: bool },
        Abandoned { generation: u64 },
    }

    fn restart_member_key(
        entry: &meerkat_mob::runtime::MobMemberListEntry,
        mob_id: &str,
    ) -> TrackedAgentEventStream {
        let (runtime_id, fence_token) = entry.binding_atoms().expect("member binding atoms");
        TrackedAgentEventStream {
            mob_id: mob_id.to_string(),
            durable_identity: durable_identity_label(&entry.labels),
            member_identity: entry.agent_identity.clone(),
            runtime_id,
            fence_token,
        }
    }

    async fn restart_member_entry(handle: &MobHandle) -> meerkat_mob::runtime::MobMemberListEntry {
        let mut entries = handle.list_members_including_retiring().await;
        assert_eq!(entries.len(), 1, "one durable member");
        entries.remove(0)
    }

    /// One run's console frames for `session_id`, in timeline order, with
    /// the typed prompt of its `run_started`.
    async fn session_timeline(
        runtime: &UnifiedRuntime,
        session_id: &meerkat_core::types::SessionId,
    ) -> Vec<crate::console_contracts::ConsoleIdentityEventEnvelope> {
        runtime
            .console_events()
            .replay_all(None)
            .await
            .expect("console replay")
            .into_iter()
            .filter(|frame| frame.data.get("session_id") == Some(&json!(session_id)))
            .collect()
    }

    fn run_started_prompt(
        frame: &crate::console_contracts::ConsoleIdentityEventEnvelope,
    ) -> Option<String> {
        frame
            .data
            .get("input")
            .cloned()
            .and_then(|input| serde_json::from_value::<meerkat_core::types::RunInput>(input).ok())
            .and_then(|input| input.prompt_text())
    }

    fn assert_one_attributed_run(
        frames: &[crate::console_contracts::ConsoleIdentityEventEnvelope],
        prompt: &str,
    ) {
        let types: Vec<&str> = frames
            .iter()
            .map(|frame| frame.event_type.as_str())
            .collect();
        assert_eq!(types.first(), Some(&"run_started"), "timeline: {types:?}");
        assert_eq!(types.get(1), Some(&"turn_started"), "timeline: {types:?}");
        assert_eq!(
            types.last(),
            Some(&"interaction_complete"),
            "timeline: {types:?}"
        );
        assert_eq!(
            types.iter().filter(|kind| **kind == "run_started").count(),
            1,
            "one run: {types:?}"
        );
        assert_eq!(run_started_prompt(&frames[0]).as_deref(), Some(prompt));
        let sequences: Vec<u64> = frames
            .iter()
            .map(|frame| {
                frame
                    .data
                    .get("source_sequence")
                    .and_then(serde_json::Value::as_u64)
                    .expect("source sequence")
            })
            .collect();
        let first = sequences.first().copied().expect("frames carry sequences");
        assert_eq!(
            sequences,
            (first..first + frames.len() as u64).collect::<Vec<_>>(),
            "meerkat's own contiguous sequence for the run, none missing or repeated"
        );
        let run_id = frames[0]
            .data
            .get("run_id")
            .filter(|run_id| !run_id.is_null())
            .expect("run_started carries its typed run id")
            .clone();
        for frame in frames {
            if let Some(frame_run) = frame.data.get("run_id") {
                assert_eq!(
                    frame_run, &run_id,
                    "{} is attributed to the run it belongs to",
                    frame.event_type
                );
            }
        }
        for kind in ["turn_started", "interaction_complete"] {
            let frame = frames
                .iter()
                .find(|frame| frame.event_type == kind)
                .expect("frame present");
            assert_eq!(frame.data.get("run_id"), Some(&run_id), "{kind} lineage");
        }
    }

    /// The restore path the forwarder serves, from before the restored mob
    /// runs: after a restart the persisted member is listed Active with its
    /// restored binding while Core holds it Dormant (no actor serves its
    /// session), and its mob stays Stopped until activation resumes it. The
    /// forwarder skips the member there as it does while the mob runs: it
    /// asks the mob actor nothing for it, and parks, backs off and warns
    /// about nothing. Activation keeps it Dormant; a delivery then wakes it
    /// and its first run completes before the forwarder's next pass. That
    /// pass attaches at once and replays the woken actor's retained events
    /// from its first, so the console timeline carries the run exactly:
    /// `run_started` (its own prompt), `turn_started`, through its terminal,
    /// all with the run's typed lineage. RED on the base: the stopped mob's
    /// pass subscribed, was refused, and parked the member.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_restored_members_first_run_reaches_the_console_after_its_wake() {
        let mob_id = "console-replay-restore-wake";
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");
        let (first, first_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        let session_id = commit_restart_member_turn(&first_identity, "before restart").await;
        first.shutdown().await;

        let boot = boot_persistent_before_activation(mob_id, &mob_path, &state_root).await;
        // The test takes over the forwarder's steps; the runtime's own
        // forwarder is stopped and the console drain is fed from here.
        let ingress = boot.runtime.install_test_event_ingress().await;
        let handle = boot.runtime.mob_handle();
        let mut forwarder = DrivenForwarder::new();

        let restored = restart_member_entry(&handle).await;
        assert_eq!(restored.status, MobMemberStatus::Active);
        let key = restart_member_key(&restored, mob_id);
        assert_eq!(handle.status_observation_snapshot(), MobState::Stopped);
        assert!(
            handle.member_unmaterialized(&restored.agent_identity),
            "the restart seated the member Dormant"
        );
        let ((), log) =
            crate::test_diagnostics::capture_warnings(forwarder.reconcile(&handle, &None)).await;
        assert!(
            forwarder.tracked.current.is_empty() && forwarder.subscribe_failures.is_empty(),
            "the Stopped mob's Dormant member is skipped: nothing attached, parked or backed off"
        );
        assert!(!log.contains("failed to subscribe"), "{log}");

        let identity_runtime = boot.identity_runtime.clone();
        let runtime = boot.activate().await;
        assert_eq!(
            restart_member_key(&restart_member_entry(&handle).await, mob_id),
            key,
            "the Resume route kept the restored binding"
        );
        assert!(
            handle.member_unmaterialized(&key.member_identity),
            "activation left the member Dormant"
        );
        forwarder.reconcile(&handle, &None).await;
        assert!(
            forwarder.tracked.current.is_empty() && forwarder.subscribe_failures.is_empty(),
            "the running mob's Dormant member is skipped too"
        );

        // A delivery wakes the member; its run completes before the next
        // pass.
        let revived = commit_restart_member_turn(&identity_runtime, "after restart").await;
        assert_eq!(revived, session_id);
        assert!(
            forwarder.tracked.current.is_empty(),
            "the run finished unobserved"
        );
        forwarder.reconcile(&handle, &None).await;
        assert!(
            forwarder
                .tracked
                .current
                .get(&key)
                .is_some_and(|attachment| attachment.actor.is_some()),
            "the pass after the wake attached to the woken actor at once"
        );
        assert!(forwarder.subscribe_failures.is_empty());

        forwarder.forward_terminals(&runtime, &ingress, 1).await;
        assert_one_attributed_run(
            &session_timeline(&runtime, &session_id).await,
            "after restart",
        );

        runtime.shutdown().await;
    }

    /// The lazy restart path the forwarder serves: the restart seats the
    /// member Dormant (meerkat-mob `runtime/boot_plan.rs`: a fresh process
    /// materializes no member without recovery work), and while Core holds
    /// it unmaterialized a pass asks the mob actor nothing for it, backs
    /// nothing off and warns about nothing. The delivery that wakes it after
    /// boot changes the machine state, and the pass that change runs
    /// attaches at once, with no backoff to wait out, replaying the woken
    /// actor's events from its first: the console timeline carries the run
    /// from `run_started` through its terminal, exactly once. RED on the
    /// base: the dormant member's refused subscription warned and backed off,
    /// so the pass after its wake waited out that backoff.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_dormant_member_woken_after_boot_is_forwarded_from_its_first_event() {
        let mob_id = "console-dormant-wake";
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");
        let (first, first_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        let session_id = commit_restart_member_turn(&first_identity, "before restart").await;
        first.shutdown().await;

        let boot = boot_persistent_before_activation(mob_id, &mob_path, &state_root).await;
        // The test takes over the forwarder's steps; the runtime's own
        // forwarder is stopped and the console drain is fed from here.
        let ingress = boot.runtime.install_test_event_ingress().await;
        let identity_runtime = boot.identity_runtime.clone();
        let runtime = boot.activate().await;
        let handle = runtime.mob_handle();
        let key = restart_member_key(&restart_member_entry(&handle).await, mob_id);
        assert_eq!(handle.status_observation_snapshot(), MobState::Running);
        assert!(
            handle.member_unmaterialized(&key.member_identity),
            "the restart seated the member Dormant"
        );

        let mut forwarder = DrivenForwarder::new();
        let ((), log) =
            crate::test_diagnostics::capture_warnings(forwarder.reconcile(&handle, &None)).await;
        assert!(
            forwarder.tracked.current.is_empty() && forwarder.subscribe_failures.is_empty(),
            "nothing is attached and nothing is backed off for the dormant member"
        );
        assert!(!log.contains("failed to subscribe"), "{log}");

        // A delivery wakes the member; its run completes before the next
        // pass.
        let revived = commit_restart_member_turn(&identity_runtime, "after the wake").await;
        assert_eq!(revived, session_id);
        forwarder.reconcile(&handle, &None).await;
        assert!(
            forwarder
                .tracked
                .current
                .get(&key)
                .is_some_and(|attachment| attachment.actor.is_some()),
            "the pass after the wake attached at once"
        );
        forwarder.forward_terminals(&runtime, &ingress, 1).await;
        assert_one_attributed_run(
            &session_timeline(&runtime, &session_id).await,
            "after the wake",
        );

        runtime.shutdown().await;
    }

    /// A subscription the forwarder opens for a member that is not
    /// materialized would attach only at the member's wake: the forwarder
    /// skips it, as it skips a member it finds unmaterialized, so a member
    /// released between a pass's check and its subscription (as a mob's
    /// teardown releases its members) is never attached. RED on the base:
    /// the deferred subscription came back as a stream and the pass
    /// attached it, the race behind
    /// `reconcile_neither_retries_nor_warns_for_a_member_of_a_mob_shutting_down`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_subscription_of_an_unmaterialized_member_is_skipped_not_attached() {
        let mob_id = "console-unmaterialized-subscribe";
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");
        let (first, first_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        commit_restart_member_turn(&first_identity, "before restart").await;
        first.shutdown().await;

        let boot = boot_persistent_before_activation(mob_id, &mob_path, &state_root).await;
        // The runtime's own forwarder is stopped, so only this row subscribes.
        let _ingress = boot.runtime.install_test_event_ingress().await;
        let runtime = boot.activate().await;
        let handle = runtime.mob_handle();
        let key = restart_member_key(&restart_member_entry(&handle).await, mob_id);
        assert!(
            handle.member_unmaterialized(&key.member_identity),
            "the restart seated the member Dormant"
        );

        let subscription =
            subscribe_agent_events_for_console_forwarder(&handle, &key.member_identity, true, true)
                .await
                .expect("the subscription answers");
        assert!(
            matches!(subscription, ForwarderSubscription::NotMaterialized),
            "a subscription that would attach only at the member's wake is skipped, not attached"
        );
        drop(subscription);
        runtime.shutdown().await;
    }

    /// The console projection's frames of `session_id` that only a read of
    /// the session's history writes. Read without naming an identity, so the
    /// read itself asks for no backfill.
    async fn session_history_frames(
        console: &crate::console_aggregator::MetaConsoleAggregator,
        session_id: &meerkat_core::types::SessionId,
    ) -> Vec<crate::console_aggregator::ConsoleFrame> {
        let session = session_id.to_string();
        console
            .query_timeline_windowed(crate::console_aggregator::ConsoleTimelineWindowQuery {
                limit: 1_000,
                ..crate::console_aggregator::ConsoleTimelineWindowQuery::default()
            })
            .await
            .expect("read the console timeline")
            .frames
            .into_iter()
            .filter(|frame| {
                frame.session_id.as_deref() == Some(session.as_str())
                    && frame.source.kind
                        == crate::console_aggregator::ConsoleFrameSourceKind::SessionHistory
            })
            .collect()
    }

    /// Wait until the console holds a history frame of `session_id` that
    /// carries `text`.
    async fn await_session_history_text(
        console: &crate::console_aggregator::MetaConsoleAggregator,
        session_id: &meerkat_core::types::SessionId,
        text: &str,
    ) {
        let deadline = tokio::time::Instant::now() + crate::test_wait::STRUCTURAL_BACKSTOP;
        loop {
            let frames = session_history_frames(console, session_id).await;
            if frames
                .iter()
                .any(|frame| frame.payload.to_string().contains(text))
            {
                return;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "no history frame of {session_id} carries {text:?}: {frames:#?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The lazy restart path the console backfill serves: the restart seats
    /// the member Dormant, and the backfill the console's registration
    /// starts asks Core for none of its status and reads none of its history
    /// (a Dormant member's status read loads its durable session, and
    /// nothing of it changes until it runs). The delivery that wakes it
    /// changes that: once it is live the console reads its history, the turn
    /// before the restart included. RED on the base: the boot pass asked Core
    /// for the Dormant member's status and read its whole history.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_console_backfill_reads_a_dormant_member_only_after_its_wake() {
        let mob_id = "console-dormant-backfill";
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");
        let (first, first_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        let session_id = commit_restart_member_turn(&first_identity, "before restart").await;
        first.shutdown().await;

        let (runtime, identity_runtime) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        let handle = runtime.mob_handle();
        let member = restart_member_entry(&handle).await.agent_identity;
        assert!(
            handle.member_unmaterialized(&member),
            "the restart seated the member Dormant"
        );
        runtime
            .initialize_console_projection_with_policy(Arc::new(
                crate::AllowAllConsoleVisibilityPolicy,
            ))
            .expect("initialize the console projection");
        let console = runtime
            .console_projection
            .get()
            .expect("the console projection");
        let converged = tokio::time::timeout(
            crate::test_wait::STRUCTURAL_BACKSTOP,
            console.history_backfill_converged(),
        )
        .await;
        assert_eq!(
            crate::console_aggregator::core_status_reads::count(&session_id.to_string()),
            0,
            "the boot backfill asks Core for no status of the Dormant member"
        );
        assert!(
            session_history_frames(console, &session_id)
                .await
                .is_empty(),
            "the boot backfill reads no history of the Dormant member"
        );
        assert!(
            converged.is_ok(),
            "the boot backfill converges while the member is Dormant"
        );
        assert!(
            handle.member_unmaterialized(&member),
            "nothing woke the member"
        );

        // The delivery that wakes the member; its history is read after it.
        commit_restart_member_turn(&identity_runtime, "after the wake").await;
        await_session_history_text(console, &session_id, "before restart").await;

        runtime.shutdown().await;
    }

    /// An explicit read of a Dormant member's timeline still reads its
    /// history on demand, and wakes nothing: only the backfill's
    /// runtime-wide passes skip a member that is not materialized. The read
    /// asks Core for none of the member's status (which would load its
    /// durable session a second time): the refresh it owes waits for the
    /// member's wake.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_dormant_members_timeline_read_reads_its_history_on_demand() {
        let mob_id = "console-dormant-timeline";
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");
        let (first, first_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        let session_id = commit_restart_member_turn(&first_identity, "before restart").await;
        first.shutdown().await;

        let (runtime, _identity_runtime) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        let handle = runtime.mob_handle();
        let member = restart_member_entry(&handle).await.agent_identity;
        assert!(
            handle.member_unmaterialized(&member),
            "the restart seated the member Dormant"
        );
        runtime
            .initialize_console_projection_with_policy(Arc::new(
                crate::AllowAllConsoleVisibilityPolicy,
            ))
            .expect("initialize the console projection");
        let console = runtime
            .console_projection
            .get()
            .expect("the console projection");

        console
            .query_timeline_windowed(crate::console_aggregator::ConsoleTimelineWindowQuery {
                identity: Some(RESTART_MEMBER.to_string()),
                ..crate::console_aggregator::ConsoleTimelineWindowQuery::default()
            })
            .await
            .expect("read the member's timeline");
        await_session_history_text(console, &session_id, "before restart").await;
        assert_eq!(
            crate::console_aggregator::core_status_reads::count(&session_id.to_string()),
            0,
            "the timeline read asks Core for no status of the Dormant member"
        );
        assert!(
            handle.member_unmaterialized(&member),
            "the timeline read woke nothing"
        );

        runtime.shutdown().await;
    }

    /// The member model of the boot-resume row. With `tool_round`, its first
    /// call that offers tools answers one call of the first tool, so the
    /// run's first round commits; with `hold`, every later call stays open,
    /// so the run is still open when its process stops; otherwise a call
    /// answers text and ends the run.
    struct ResumableRunClient {
        tool_round: bool,
        hold: bool,
        calls: std::sync::atomic::AtomicUsize,
        held: tokio::sync::Semaphore,
    }

    impl ResumableRunClient {
        fn new(tool_round: bool, hold: bool) -> Self {
            Self {
                tool_round,
                hold,
                calls: std::sync::atomic::AtomicUsize::new(0),
                held: tokio::sync::Semaphore::new(0),
            }
        }
    }

    #[async_trait::async_trait]
    impl meerkat_client::LlmClient for ResumableRunClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a meerkat_client::LlmRequest,
        ) -> meerkat_client::types::LlmStream<'a> {
            use meerkat_client::LlmEvent;

            let call = self.calls.fetch_add(1, Ordering::SeqCst);
            let usage = LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    meerkat_core::Provider::OpenAI,
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            };
            if self.tool_round
                && call == 0
                && let Some(tool) = request.tools.first()
            {
                let name = tool.name.to_string();
                return Box::pin(async_stream::try_stream! {
                    yield LlmEvent::ToolCallComplete {
                        id: "resumable-round-call".to_string(),
                        name,
                        args: json!({}),
                        meta: None,
                    };
                    yield usage;
                    yield LlmEvent::Done {
                        outcome: meerkat_client::LlmDoneOutcome::success(
                            meerkat_core::StopReason::ToolUse,
                        ),
                    };
                });
            }
            if self.hold {
                self.held.add_permits(1);
                return Box::pin(async_stream::try_stream! {
                    std::future::pending::<()>().await;
                    yield usage;
                });
            }
            Box::pin(async_stream::try_stream! {
                yield LlmEvent::TextDelta {
                    delta: "resumed".to_string(),
                    meta: None,
                };
                yield usage;
                yield LlmEvent::Done {
                    outcome: meerkat_client::LlmDoneOutcome::success(
                        meerkat_core::StopReason::EndTurn,
                    ),
                };
            })
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::OpenAI
        }

        async fn health_check(&self) -> Result<(), meerkat_client::LlmError> {
            Ok(())
        }
    }

    /// A member build preparer that holds every build at its gate until the
    /// test opens it, counting the builds that reached it.
    struct GatedBuildPreparer {
        open: tokio::sync::watch::Sender<bool>,
        entered: tokio::sync::watch::Sender<usize>,
    }

    impl GatedBuildPreparer {
        fn closed() -> Self {
            Self {
                open: tokio::sync::watch::channel(false).0,
                entered: tokio::sync::watch::channel(0).0,
            }
        }

        fn open(&self) {
            self.open.send_replace(true);
        }

        async fn wait_entered(&self) {
            let mut entered = self.entered.subscribe();
            entered
                .wait_for(|count| *count > 0)
                .await
                .expect("the preparer's entry count stays published");
        }
    }

    #[async_trait::async_trait]
    impl meerkat_mob::MemberBuildPreparer for GatedBuildPreparer {
        async fn prepare_member_build(
            &self,
            _request: meerkat_mob::MemberBuildPreparation,
        ) -> Result<meerkat_mob::MemberBuildPrepared, meerkat_mob::MemberBuildPreparationRefusal>
        {
            self.entered.send_modify(|count| *count += 1);
            let mut open = self.open.subscribe();
            while !*open.borrow_and_update() {
                if open.changed().await.is_err() {
                    break;
                }
            }
            Ok(meerkat_mob::MemberBuildPrepared::Prepared)
        }
    }

    const RESUMED_MEMBER: &str = "durable-worker";

    /// A persistent composition over `mob_path` and `state_root` whose one
    /// profile, `worker`, is a durable turn-driven worker served by
    /// `client`; `preparer`, when given, is asked before every member build.
    async fn durable_worker_runtime(
        mob_id: &str,
        mob_path: &std::path::Path,
        state_root: &std::path::Path,
        client: Arc<dyn meerkat_client::LlmClient>,
        preparer: Option<Arc<dyn meerkat_mob::MemberBuildPreparer>>,
    ) -> UnifiedRuntime {
        std::fs::create_dir_all(state_root).expect("state root");
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"{mob_id}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\
             runtime_mode = \"turn_driven\"\nexternal_addressable = true\ndurable = true\n\n\
             [profiles.worker.tools]\ncomms = true\n"
        ))
        .expect("mob definition");
        let (storage, provenance) =
            crate::mob_composition_manifest::persistent_mob_storage(mob_path.to_path_buf())
                .expect("open persistent mob storage");
        let mut spec = MobBootstrapSpec::persistent(
            definition,
            storage,
            provenance,
            state_root.to_path_buf(),
            16,
        )
        .await
        .expect("compose persistent Meta stores")
        // These restarts happen in one process: child mobs stay
        // process-bound, as in `boot_persistent_before_activation`.
        .with_child_mob_storage(crate::ChildMobStorage::ProcessBound)
        .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
            allow_ephemeral_sessions: true,
            notify_orchestrator_on_resume: true,
            default_llm_client: Some(client),
        });
        if let Some(preparer) = preparer {
            spec = spec.with_member_build_preparer(preparer);
        }
        UnifiedRuntime::bootstrap(
            spec,
            MetaConfig {
                modules: Vec::new(),
                discovery: crate::types::DiscoverySpec {
                    namespace: mob_id.to_string(),
                    modules: Vec::new(),
                },
                pre_spawn: Vec::new(),
            },
            Duration::from_secs(2),
        )
        .await
        .expect("bootstrap unified runtime")
    }

    /// A run resumed at boot reaches the console from its resume, through a
    /// pass that runs while the resumed member is still waking. The first
    /// boot leaves a durable worker's run open after its first round, and the
    /// graceful shutdown keeps it. The restart wakes the worker at boot to
    /// resume the run, and a build preparer holds that wake at its gate, so
    /// the member is Waking while the mob runs: the pass asks nothing for it,
    /// backs nothing off and warns about nothing. Once the gate opens the
    /// member goes live, and the next pass attaches at once and replays the
    /// woken actor's events from its first, so the resumed run reaches the
    /// console from `run_resumed` to `run_completed`, each event once. RED on
    /// the base: the pass during the wake was refused, warned, and backed the
    /// member off.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_run_resumed_at_boot_is_forwarded_from_its_resume_through_a_pass_during_its_wake() {
        let mob_id = "console-boot-resume";
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");

        // The first boot: the worker's run commits one round and stays open.
        let held = Arc::new(ResumableRunClient::new(true, true));
        let mut first =
            durable_worker_runtime(mob_id, &mob_path, &state_root, held.clone(), None).await;
        first
            .activate_without_identity_context()
            .await
            .expect("activate the first boot");
        first
            .spawn(SpawnMemberSpec::from_wire(
                "worker".to_string(),
                RESUMED_MEMBER.to_string(),
                None,
                None,
                None,
            ))
            .await
            .expect("the durable worker spawns");
        first
            .start_member_turn(
                RESUMED_MEMBER,
                meerkat_core::types::ContentInput::Text("resume after the restart".to_string()),
                meerkat_core::types::HandlingMode::Queue,
                meerkat_mob::MemberTurnOptions::new(),
                None,
            )
            .await
            .expect("the turn is admitted");
        tokio::time::timeout(Duration::from_secs(30), held.held.acquire())
            .await
            .expect("the run reaches its second model call")
            .expect("the model gate")
            .forget();
        first.shutdown().await;
        drop(first);

        // The restart: the boot wake that resumes the run is held at the
        // build preparer's gate.
        let preparer = Arc::new(GatedBuildPreparer::closed());
        let mut runtime = tokio::time::timeout(
            Duration::from_mins(1),
            durable_worker_runtime(
                mob_id,
                &mob_path,
                &state_root,
                Arc::new(ResumableRunClient::new(false, false)),
                Some(preparer.clone()),
            ),
        )
        .await
        .expect("the restart composes, its mob left Stopped until the activation");
        let ingress = runtime.install_test_event_ingress().await;
        let handle = runtime.mob_handle();
        let member = AgentIdentity::from(RESUMED_MEMBER);
        let mut forwarder = DrivenForwarder::new();
        {
            let activation = runtime.activate_without_identity_context();
            tokio::pin!(activation);
            let mut activated = None;
            tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    tokio::select! {
                        result = &mut activation, if activated.is_none() => {
                            activated = Some(result);
                        }
                        () = preparer.wait_entered() => break,
                    }
                }
            })
            .await
            .expect("the boot wake that resumes the run asks the build preparer");
            assert_eq!(
                handle.status_observation_snapshot(),
                MobState::Running,
                "the boot wake runs on a running mob"
            );
            assert!(
                handle.member_unmaterialized(&member),
                "the held boot wake keeps the member waking"
            );
            let ((), log) =
                crate::test_diagnostics::capture_warnings(forwarder.reconcile(&handle, &None))
                    .await;
            assert!(
                forwarder.tracked.current.is_empty() && forwarder.subscribe_failures.is_empty(),
                "nothing is attached and nothing is backed off for the waking member"
            );
            assert!(!log.contains("failed to subscribe"), "{log}");

            preparer.open();
            match activated {
                Some(result) => result,
                None => activation.await,
            }
            .expect("the restart activates");
        }

        tokio::time::timeout(Duration::from_secs(30), async {
            while handle.member_unmaterialized(&member) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the resumed member goes live once the gate opens");
        forwarder.reconcile(&handle, &None).await;
        assert!(
            forwarder
                .tracked
                .current
                .values()
                .any(|attachment| attachment.actor.is_some()),
            "the pass after the wake attached at once"
        );
        let steps = forwarder.forward_terminals(&runtime, &ingress, 1).await;
        let events: Vec<(uuid::Uuid, &'static str)> = steps
            .iter()
            .filter_map(|step| match step {
                ForwarderStep::Event(envelope) => {
                    Some((envelope.event_id, agent_event_type(&envelope.payload)))
                }
                ForwarderStep::Closed { .. } | ForwarderStep::Abandoned { .. } => None,
            })
            .collect();
        let kinds: Vec<&str> = events.iter().map(|(_, kind)| *kind).collect();
        let resumed = kinds
            .iter()
            .position(|kind| *kind == "run_resumed")
            .unwrap_or_else(|| panic!("the resumed run's resume is forwarded: {kinds:?}"));
        let completed = kinds
            .iter()
            .position(|kind| *kind == "run_completed")
            .unwrap_or_else(|| panic!("the resumed run's terminal is forwarded: {kinds:?}"));
        assert!(resumed < completed, "{kinds:?}");
        for kind in ["run_resumed", "run_completed"] {
            assert_eq!(
                kinds.iter().filter(|seen| **seen == kind).count(),
                1,
                "{kind} once: {kinds:?}"
            );
        }
        let distinct: HashSet<uuid::Uuid> = events.iter().map(|(id, _)| *id).collect();
        assert_eq!(distinct.len(), events.len(), "each event once: {kinds:?}");

        runtime.shutdown().await;
    }

    /// Stage resume outcomes on the pending activation a restart left, ahead
    /// of the real `MobHandle::resume`.
    async fn inject_activation_outcomes(
        runtime: &UnifiedRuntime,
        max_consecutive_stalls: u32,
        outcomes: Vec<meerkat_mob::MobError>,
    ) {
        let mut slot = runtime.default_mob().pending_mob_activation.lock().await;
        let pending = slot
            .as_mut()
            .expect("restarting a Stopped persistent mob stages an activation");
        pending.set_stall_policy_for_test(
            crate::mob_activation_retry::ActivationStallPolicy::with_max_consecutive_stalls(
                max_consecutive_stalls,
            ),
        );
        pending.inject_resume_outcomes_for_test(outcomes);
    }

    fn restart_member_activation_stall() -> meerkat_mob::MobError {
        meerkat_mob::MobError::LifecycleOperationProgressStalled {
            intent: "explicit_resume".to_string(),
            member_id: Some(meerkat_mob::AgentIdentity::from(RESTART_MEMBER)),
            stage: "resume_member",
        }
    }

    /// Boot, commit a turn, shut down, and boot again up to the activation.
    async fn restart_before_activation(
        mob_id: &str,
        temp: &tempfile::TempDir,
    ) -> (
        PersistentBootBeforeActivation,
        meerkat_core::types::SessionId,
    ) {
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");
        let (first, first_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        let session_id = commit_restart_member_turn(&first_identity, "before restart").await;
        first.shutdown().await;
        (
            boot_persistent_before_activation(mob_id, &mob_path, &state_root).await,
            session_id,
        )
    }

    /// Wait (bounded) until the mob's native lifecycle owner has closed its
    /// admission.
    async fn admission_closes(
        mut closed: tokio::sync::watch::Receiver<Option<meerkat_mob::MobAdmissionCloseReason>>,
    ) -> bool {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while closed.borrow_and_update().is_none() {
                if closed.changed().await.is_err() {
                    return;
                }
            }
        })
        .await
        .is_ok()
            && closed.borrow().is_some()
    }

    /// D67: a stopped resume whose staged activation is never consumed (the
    /// identity roster failed before the lift, so the runtime is dropped
    /// with the activation still in its state) does not keep the otherwise
    /// idle mob publicly owned: dropping the runtime lets the native owner
    /// close its admission instead of waiting forever.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_unconsumed_stopped_resume_activation_lets_the_idle_mob_close() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (boot, _) = restart_before_activation("activation-never-consumed", &temp).await;
        assert!(
            boot.runtime
                .default_mob()
                .pending_mob_activation
                .lock()
                .await
                .is_some(),
            "the restart staged an activation"
        );
        let closed = boot.runtime.mob_handle().observer().admission_closed();
        drop(boot);
        assert!(
            admission_closes(closed).await,
            "the dropped runtime's idle mob closes despite its unconsumed activation"
        );
    }

    /// D67: the exported identity-first context is a public owner. Kept
    /// across dropping the runtime, it keeps the mob owned and stays usable
    /// (a tracked operation runs through it); releasing it lets the idle mob
    /// close.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_retained_identity_first_context_export_keeps_the_mob_owned() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime) = boot_identity_first_persistent(
            "retained-context-export",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
        )
        .await;
        let exported = runtime
            .identity_first_context()
            .expect("identity-first context export");
        let closed = runtime.mob_handle().observer().admission_closed();
        drop(identity_runtime);
        drop(runtime);
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        assert!(
            closed.borrow().is_none(),
            "the retained export keeps the mob publicly owned"
        );
        exported
            .refresh_desired_topology_tracked()
            .await
            .expect("the retained export stays usable");
        drop(exported);
        assert!(
            admission_closes(closed).await,
            "releasing the export lets the idle mob close"
        );
    }

    /// A reviewed attachment control for exactly one server that allows its
    /// live apply and refuses persistence (the requests below are live-only).
    struct LiveOnlyControl(meerkat_core::mcp_config::McpServerConfig);

    impl meerkat_core::mcp_attachment::McpAttachmentAuthority for LiveOnlyControl {
        fn server(&self) -> &meerkat_core::mcp_config::McpServerConfig {
            &self.0
        }

        fn authorize_apply(
            &self,
        ) -> Result<(), meerkat_core::mcp_attachment::McpAttachmentRefusal> {
            Ok(())
        }

        fn authorize_persist(
            &self,
            _scope: meerkat_core::mcp_config::McpScope,
        ) -> Result<(), meerkat_core::mcp_attachment::McpAttachmentRefusal> {
            Err(meerkat_core::mcp_attachment::McpAttachmentRefusal::Denied)
        }
    }

    fn live_only_attachment() -> meerkat_core::mcp_attachment::LiveMcpAttachment {
        live_only_attachment_of(meerkat_core::mcp_config::McpServerConfig::stdio(
            "member-attached",
            "/bin/true",
            Vec::new(),
            std::collections::HashMap::new(),
        ))
    }

    fn live_only_attachment_of(
        server: meerkat_core::mcp_config::McpServerConfig,
    ) -> meerkat_core::mcp_attachment::LiveMcpAttachment {
        meerkat_core::mcp_attachment::LiveMcpAttachment {
            control: Arc::new(LiveOnlyControl(server.clone())),
            server,
            persist: None,
        }
    }

    /// Ask a non-waiting attach entry until it answers anything but `Busy`.
    ///
    /// The entry answers `Busy` while anyone holds the session's turn
    /// boundary, and a committed turn does not prove that nobody does: the
    /// post-commit checkpoint and every observation read take it too.
    /// `Busy` grants nothing and leaves the decision to the caller's owner;
    /// this owner waits on the boundary itself, never on a timer, and asks
    /// again, within the structural backstop.
    async fn attach_between_turns<F, Fut>(
        sessions: &dyn meerkat_mob::MobSessionService,
        session_id: &meerkat_core::types::SessionId,
        mut attempt: F,
    ) -> Result<
        meerkat_core::mcp_attachment::LiveMcpAttachmentReceipt,
        meerkat_core::mcp_attachment::LiveMcpAttachError,
    >
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<
                Output = Result<
                    meerkat_core::mcp_attachment::LiveMcpAttachmentReceipt,
                    meerkat_core::mcp_attachment::LiveMcpAttachError,
                >,
            >,
    {
        let deadline = tokio::time::Instant::now() + crate::test_wait::STRUCTURAL_BACKSTOP;
        loop {
            let answer = attempt().await;
            if !matches!(
                answer,
                Err(meerkat_core::mcp_attachment::LiveMcpAttachError::Busy)
            ) {
                return answer;
            }
            match tokio::time::timeout_at(
                deadline,
                sessions.acquire_runtime_turn_finalization_guard(session_id),
            )
            .await
            {
                Ok(guard) => drop(guard.expect("the session's turn boundary")),
                Err(_) => return answer,
            }
        }
    }

    /// The member's live MCP attachment reaches its actual session owner's
    /// non-waiting entry. The owner refuses a session with no live actor as
    /// not current (its own answer, not the trait default), answers `Busy`
    /// at once while the session's turn boundary is held, and a live
    /// ungoverned member (no governed construction built it a router) has
    /// no attachment surface. Through the public identity entry an unknown
    /// identity is not current and the member gets its owner's answer.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_member_live_mcp_attachment_reaches_its_session_owner() {
        use meerkat_core::mcp_attachment::{LiveMcpAttachError, McpAttachmentRefusal};
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime) = boot_identity_first_persistent(
            "member-live-mcp",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
        )
        .await;
        let session_id = commit_restart_member_turn(&identity_runtime, "before attach").await;
        let owner = runtime
            .mob_runtime()
            .controller_pin_source()
            .expect("the persistent runtime records its session owner");
        let sessions = Arc::clone(
            runtime
                .mob_runtime()
                .session_service()
                .expect("the persistent runtime has a session service"),
        );

        assert_eq!(
            owner
                .try_attach_live_mcp_server(
                    &meerkat_core::types::SessionId::new(),
                    live_only_attachment(),
                )
                .await
                .map(|receipt| receipt.outcome),
            Err(LiveMcpAttachError::Refused(
                McpAttachmentRefusal::NotCurrent
            )),
            "a session without a live actor is the owner's not-current refusal"
        );
        // The entry never waits: under a held turn boundary it answers
        // `Busy` at once and attaches nothing.
        let held = sessions
            .acquire_runtime_turn_finalization_guard(&session_id)
            .await
            .expect("the session's turn boundary");
        assert_eq!(
            owner
                .try_attach_live_mcp_server(&session_id, live_only_attachment())
                .await
                .map(|receipt| receipt.outcome),
            Err(LiveMcpAttachError::Busy),
            "a held turn boundary answers Busy at once"
        );
        drop(held);
        let owner_entry = owner.as_ref();
        let session = &session_id;
        assert_eq!(
            attach_between_turns(sessions.as_ref(), session, move || {
                owner_entry.try_attach_live_mcp_server(session, live_only_attachment())
            })
            .await
            .map(|receipt| receipt.outcome),
            Err(LiveMcpAttachError::Unsupported),
            "the live ungoverned member's actor has no attachment surface"
        );

        let view = runtime.identity_runtime().expect("identity runtime export");
        let unknown =
            crate::identity_first::AgentIdentity::parse("unknown:live-mcp").expect("identity");
        assert_eq!(
            view.attach_live_mcp_server(&unknown, live_only_attachment())
                .await
                .map(|receipt| receipt.outcome),
            Err(LiveMcpAttachError::Refused(
                McpAttachmentRefusal::NotCurrent
            ))
        );
        let member = crate::identity_first::AgentIdentity::parse(RESTART_MEMBER).expect("identity");
        let (view_entry, member_identity) = (&view, &member);
        assert_eq!(
            attach_between_turns(sessions.as_ref(), session, move || {
                view_entry.attach_live_mcp_server(member_identity, live_only_attachment())
            })
            .await
            .map(|receipt| receipt.outcome),
            Err(LiveMcpAttachError::Unsupported)
        );
    }

    /// Always the same readiness, for the identity-bound attempt below.
    struct FixedReadiness(meerkat_core::mcp_attachment::McpAttachmentReadiness);

    #[async_trait::async_trait]
    impl meerkat_core::mcp_attachment::McpAttachmentAttemptObserver for FixedReadiness {
        async fn observe(
            &self,
            _tool: &str,
        ) -> meerkat_core::mcp_attachment::McpAttachmentReadiness {
            self.0.clone()
        }

        async fn wait(
            &self,
            _tool: &str,
            _timeout: Duration,
        ) -> meerkat_core::mcp_attachment::McpAttachmentReadiness {
            self.0.clone()
        }
    }

    /// The public entry's attempt answers only while its identity is still
    /// on the attached session: another session, an unknown identity or a
    /// released identity runtime is not current.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_identity_bound_attempt_answers_only_for_the_attached_session() {
        use crate::identity_first::IdentityBoundAttempt;
        use meerkat_core::mcp_attachment::{McpAttachmentAttemptObserver, McpAttachmentReadiness};
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime) = boot_identity_first_persistent(
            "identity-bound-attempt",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
        )
        .await;
        let session_id = commit_restart_member_turn(&identity_runtime, "attached").await;
        let member = crate::identity_first::AgentIdentity::parse(RESTART_MEMBER).expect("identity");
        let usable = McpAttachmentReadiness::Usable {
            connection_generation: 3,
        };
        let bound = |runtime: std::sync::Weak<crate::identity_first::IdentityRuntime>,
                     identity: crate::identity_first::AgentIdentity,
                     session: meerkat_core::types::SessionId| {
            IdentityBoundAttempt::new(
                runtime,
                identity,
                session,
                Arc::new(FixedReadiness(usable.clone())),
            )
        };
        let weak = Arc::downgrade(&identity_runtime);

        let attached = bound(weak.clone(), member.clone(), session_id.clone());
        assert_eq!(attached.observe("echo").await, usable);
        // The wait's two identity checks read the identity table, which can
        // take more than a few milliseconds on a busy host. This row is about
        // currency, so its budget is one those reads cannot exhaust; the wait
        // still answers as soon as they finish. The held-table row below pins
        // the deadline itself.
        assert_eq!(attached.wait("echo", Duration::from_secs(30)).await, usable);
        assert_eq!(
            bound(
                weak.clone(),
                member.clone(),
                meerkat_core::types::SessionId::new()
            )
            .observe("echo")
            .await,
            McpAttachmentReadiness::NotCurrent
        );
        let unknown =
            crate::identity_first::AgentIdentity::parse("unknown:bound").expect("identity");
        assert_eq!(
            bound(weak, unknown, session_id.clone())
                .observe("echo")
                .await,
            McpAttachmentReadiness::NotCurrent
        );
        assert_eq!(
            bound(std::sync::Weak::new(), member, session_id)
                .observe("echo")
                .await,
            McpAttachmentReadiness::NotCurrent
        );
        drop(runtime);
    }

    /// Answers Usable from wait() only after the identity table is held, so
    /// the identity check that follows it cannot complete in time.
    struct UsableAfterHolding {
        runtime: Arc<crate::identity_first::IdentityRuntime>,
        release: std::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    }

    #[async_trait::async_trait]
    impl meerkat_core::mcp_attachment::McpAttachmentAttemptObserver for UsableAfterHolding {
        async fn observe(
            &self,
            _tool: &str,
        ) -> meerkat_core::mcp_attachment::McpAttachmentReadiness {
            meerkat_core::mcp_attachment::McpAttachmentReadiness::Usable {
                connection_generation: 3,
            }
        }

        async fn wait(
            &self,
            _tool: &str,
            _timeout: Duration,
        ) -> meerkat_core::mcp_attachment::McpAttachmentReadiness {
            let release = self
                .release
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take()
                .expect("one wait");
            let (acquired_tx, acquired) = tokio::sync::oneshot::channel();
            let runtime = Arc::clone(&self.runtime);
            tokio::spawn(async move {
                runtime
                    .hold_identity_table_until(acquired_tx, release)
                    .await;
            });
            acquired.await.expect("the table is held");
            meerkat_core::mcp_attachment::McpAttachmentReadiness::Usable {
                connection_generation: 3,
            }
        }
    }

    /// One deadline bounds the identity-bound wait, its identity checks
    /// included: with the identity table held, a short wait returns on time
    /// and never Usable, whether the table is held before the native wait
    /// or only for the check after it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_identity_bound_wait_returns_on_time_without_usable_while_identity_is_held() {
        use crate::identity_first::IdentityBoundAttempt;
        use meerkat_core::mcp_attachment::{McpAttachmentAttemptObserver, McpAttachmentReadiness};
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime) = boot_identity_first_persistent(
            "identity-bound-deadline",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
        )
        .await;
        let session_id = commit_restart_member_turn(&identity_runtime, "attached").await;
        let member = crate::identity_first::AgentIdentity::parse(RESTART_MEMBER).expect("identity");

        // Held before the wait: the precheck cannot complete.
        let (acquired_tx, acquired) = tokio::sync::oneshot::channel();
        let (release_tx, release) = tokio::sync::oneshot::channel();
        let holder = Arc::clone(&identity_runtime);
        let held = tokio::spawn(async move {
            holder.hold_identity_table_until(acquired_tx, release).await;
        });
        acquired.await.expect("the table is held");
        let bound = IdentityBoundAttempt::new(
            Arc::downgrade(&identity_runtime),
            member.clone(),
            session_id.clone(),
            Arc::new(FixedReadiness(McpAttachmentReadiness::Usable {
                connection_generation: 3,
            })),
        );
        let answer = tokio::time::timeout(
            Duration::from_secs(5),
            bound.wait("echo", Duration::from_millis(200)),
        )
        .await
        .expect("the wait returns at its own deadline");
        assert_eq!(answer, McpAttachmentReadiness::Pending);
        let _ = release_tx.send(());
        held.await.expect("released");

        // Held only after the native wait: the final check cannot complete,
        // and the native Usable does not get through.
        let (release_tx, release) = tokio::sync::oneshot::channel();
        let bound = IdentityBoundAttempt::new(
            Arc::downgrade(&identity_runtime),
            member,
            session_id,
            Arc::new(UsableAfterHolding {
                runtime: Arc::clone(&identity_runtime),
                release: std::sync::Mutex::new(Some(release)),
            }),
        );
        let answer = tokio::time::timeout(
            Duration::from_secs(5),
            bound.wait("echo", Duration::from_millis(200)),
        )
        .await
        .expect("the wait returns at its own deadline");
        assert_eq!(answer, McpAttachmentReadiness::Pending);
        let _ = release_tx.send(());
        drop(runtime);
    }

    fn diagnosed_setup_failure() -> meerkat_core::mcp_attachment::McpStdioSetupFailure {
        meerkat_core::mcp_attachment::McpStdioSetupFailure::new(
            "tools",
            3,
            meerkat_core::mcp_attachment::McpStdioSetupPhase::Initialize,
            meerkat_core::mcp_attachment::McpStdioSetupFailureClass::Closed { exit: None },
            true,
        )
    }

    fn diagnosed_stderr_tail() -> meerkat_core::mcp_attachment::McpStdioStderrTail {
        meerkat_core::mcp_attachment::McpStdioStderrTail::new(
            "server stderr\n".to_string(),
            14,
            false,
            true,
        )
    }

    /// An attempt that failed its stdio setup: always the same typed failure
    /// and stderr tail. With `leaving`, that identity leaves the identity
    /// runtime while either diagnostic is read.
    struct DiagnosedFailure {
        leaving: Option<(
            Arc<crate::identity_first::IdentityRuntime>,
            crate::identity_first::AgentIdentity,
        )>,
    }

    impl DiagnosedFailure {
        fn readiness() -> meerkat_core::mcp_attachment::McpAttachmentReadiness {
            meerkat_core::mcp_attachment::McpAttachmentReadiness::Failed {
                detail: "the server closed during setup".to_string(),
            }
        }

        async fn read(&self) {
            if let Some((runtime, identity)) = &self.leaving {
                let _ = runtime.remove_unrecorded_for_test(identity).await;
            }
        }
    }

    #[async_trait::async_trait]
    impl meerkat_core::mcp_attachment::McpAttachmentAttemptObserver for DiagnosedFailure {
        async fn observe(
            &self,
            _tool: &str,
        ) -> meerkat_core::mcp_attachment::McpAttachmentReadiness {
            Self::readiness()
        }

        async fn wait(
            &self,
            _tool: &str,
            _timeout: Duration,
        ) -> meerkat_core::mcp_attachment::McpAttachmentReadiness {
            Self::readiness()
        }

        async fn setup_failure(
            &self,
        ) -> Option<meerkat_core::mcp_attachment::McpStdioSetupFailure> {
            self.read().await;
            Some(diagnosed_setup_failure())
        }

        async fn stderr_tail(&self) -> Option<meerkat_core::mcp_attachment::McpStdioStderrTail> {
            self.read().await;
            Some(diagnosed_stderr_tail())
        }
    }

    /// The public entry's attempt forwards its stdio setup diagnostics, the
    /// typed failure and the host-only stderr tail, only while its identity
    /// is still on the attached session: another session, an unknown
    /// identity or a released identity runtime gets `None`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_identity_bound_attempt_forwards_setup_diagnostics_only_for_the_attached_session() {
        use crate::identity_first::IdentityBoundAttempt;
        use meerkat_core::mcp_attachment::McpAttachmentAttemptObserver;
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime) = boot_identity_first_persistent(
            "identity-bound-diagnostics",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
        )
        .await;
        let session_id = commit_restart_member_turn(&identity_runtime, "attached").await;
        let member = crate::identity_first::AgentIdentity::parse(RESTART_MEMBER).expect("identity");
        let bound = |runtime: std::sync::Weak<crate::identity_first::IdentityRuntime>,
                     identity: crate::identity_first::AgentIdentity,
                     session: meerkat_core::types::SessionId| {
            IdentityBoundAttempt::new(
                runtime,
                identity,
                session,
                Arc::new(DiagnosedFailure { leaving: None }),
            )
        };
        let weak = Arc::downgrade(&identity_runtime);

        let attached = bound(weak.clone(), member.clone(), session_id.clone());
        assert_eq!(
            attached.setup_failure().await,
            Some(diagnosed_setup_failure())
        );
        assert_eq!(attached.stderr_tail().await, Some(diagnosed_stderr_tail()));

        let unknown =
            crate::identity_first::AgentIdentity::parse("unknown:diagnostics").expect("identity");
        for stale in [
            bound(
                weak.clone(),
                member.clone(),
                meerkat_core::types::SessionId::new(),
            ),
            bound(weak, unknown, session_id.clone()),
            bound(std::sync::Weak::new(), member, session_id),
        ] {
            assert_eq!(stale.setup_failure().await, None);
            assert_eq!(stale.stderr_tail().await, None);
        }
        drop(runtime);
    }

    /// An identity that leaves its runtime while a diagnostic is read gets
    /// `None`: the identity check after the read catches it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_identity_leaving_during_a_diagnostic_read_gets_none() {
        use crate::identity_first::IdentityBoundAttempt;
        use meerkat_core::mcp_attachment::McpAttachmentAttemptObserver;
        for read_tail in [false, true] {
            let temp = tempfile::tempdir().expect("temp dir");
            let (runtime, identity_runtime) = boot_identity_first_persistent(
                if read_tail {
                    "identity-leaves-tail-read"
                } else {
                    "identity-leaves-failure-read"
                },
                &temp.path().join("mob.sqlite3"),
                &temp.path().join("state"),
            )
            .await;
            let session_id = commit_restart_member_turn(&identity_runtime, "attached").await;
            let member =
                crate::identity_first::AgentIdentity::parse(RESTART_MEMBER).expect("identity");
            let leaving = IdentityBoundAttempt::new(
                Arc::downgrade(&identity_runtime),
                member.clone(),
                session_id,
                Arc::new(DiagnosedFailure {
                    leaving: Some((Arc::clone(&identity_runtime), member.clone())),
                }),
            );
            if read_tail {
                assert_eq!(leaving.stderr_tail().await, None);
            } else {
                assert_eq!(leaving.setup_failure().await, None);
            }
            assert!(
                !identity_runtime.contains(&member).await,
                "the identity left during the read"
            );
            drop(runtime);
        }
    }

    /// What the failing stdio server below writes to its stderr: it reaches
    /// the host in the attempt's tail and nothing else.
    const STDERR_SENTINEL: &str = "META-STDERR-SENTINEL-4b9d";

    /// A stdio MCP server that writes [`STDERR_SENTINEL`] to its stderr and
    /// exits before it answers `initialize`.
    fn exits_during_initialize(name: &str) -> meerkat_core::mcp_config::McpServerConfig {
        meerkat_core::mcp_config::McpServerConfig::stdio(
            name,
            "/bin/sh",
            vec![
                "-c".to_string(),
                format!("printf 'setup failed: %s\\n' '{STDERR_SENTINEL}' >&2\nexit 3\n"),
            ],
            std::collections::HashMap::new(),
        )
    }

    /// A governed identity's live stdio server that exits during
    /// `initialize` reports its typed setup failure and its stderr tail to
    /// the host through the public identity entry's attempt. The tail stays
    /// with the host: the receipt, the readiness, the failure and the tail's
    /// own `Debug` never show the server's stderr, nor does any event of the
    /// member or the mob. A retired identity's attempt forwards neither.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_identity_attempt_reports_its_failed_stdio_setup_to_the_host_only() {
        use meerkat_core::mcp_attachment::{
            McpAttachmentReadiness, McpStdioSetupFailureClass, McpStdioSetupPhase,
        };
        let dir = tempfile::tempdir().expect("temp dir");
        let mut runtime =
            super::held_identity_test_support::governed_runtime(&dir, "identity-mcp-diagnostics")
                .await;
        let identity =
            crate::identity_first::AgentIdentity::parse("mcp-diagnostics").expect("identity");
        let roster = vec![super::held_identity_test_support::member(&identity)];
        let sessions = Arc::clone(
            runtime
                .mob_runtime()
                .session_service()
                .expect("the governed runtime has a session service"),
        );
        // As the gateways wire it: the identity bridge reaches the session
        // owner's live attachment entry.
        let identity_runtime = Arc::new(crate::identity_first::IdentityRuntime::new(
            crate::identity_first::IdentityRuntimeConfig {
                continuity_store: Arc::new(
                    crate::identity_first::LocalContinuityStore::in_memory()
                        .expect("continuity store"),
                ),
                lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
                runtime_instance_id: "identity-mcp-diagnostics".to_string(),
                has_runtime_store: true,
                durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
                bridge: Some(Arc::new(
                    crate::identity_first::MobSessionBridge::with_session_service(
                        crate::gateway_wiring::identity_mob_handle(&runtime),
                        Arc::clone(&sessions),
                    )
                    .with_controller_pin_source(
                        runtime
                            .mob_runtime()
                            .controller_pin_source()
                            .expect("the governed runtime records its session owner"),
                    ),
                )),
                default_timeout: None,
            },
        ));
        super::held_identity_test_support::install_roster(&mut runtime, identity_runtime, &roster);
        runtime
            .bootstrap_installed_identity_first_context(&roster)
            .await
            .expect("the governed member is seated");
        let view = runtime.identity_runtime().expect("identity runtime export");
        // The bootstrap seats the member and builds nothing (meerkat-mob
        // `runtime/boot_plan.rs`: a seat creates no session; the member's
        // first wake does). A governed attachment needs the member's live
        // registration (`MeerkatMachine::prepare_mcp_attachment` prepares
        // only for a session with a live executor attachment), so a host
        // wakes the member before it prepares and attaches; so does this row.
        view.runtime()
            .materialize(&identity)
            .await
            .expect("wake the governed member");
        let session_id = view
            .status(&identity)
            .await
            .expect("identity status")
            .session_id
            .expect("the member's session");
        let mut mob_events = runtime.subscribe_mob_events();

        let (view_entry, member) = (&view, &identity);
        let receipt = attach_between_turns(sessions.as_ref(), &session_id, move || {
            view_entry.attach_live_mcp_server(
                member,
                live_only_attachment_of(exits_during_initialize("exits-during-initialize")),
            )
        })
        .await
        .expect("the governed member attaches");
        let readiness = receipt.attempt.wait("any", Duration::from_secs(40)).await;
        assert!(
            matches!(readiness, McpAttachmentReadiness::Failed { .. }),
            "{readiness:?}"
        );
        let failure = receipt
            .attempt
            .setup_failure()
            .await
            .expect("the attempt's typed setup failure reaches the host");
        assert_eq!(failure.server, "exits-during-initialize");
        assert_eq!(failure.phase, McpStdioSetupPhase::Initialize);
        assert!(
            matches!(failure.class, McpStdioSetupFailureClass::Closed { .. }),
            "{failure:?}"
        );
        assert!(failure.stderr_tail_retained, "{failure:?}");
        // The drain of the server's stderr can trail the attempt's failure.
        let tail = tokio::time::timeout(crate::test_wait::STRUCTURAL_BACKSTOP, async {
            loop {
                if let Some(tail) = receipt.attempt.stderr_tail().await
                    && tail.text.contains(STDERR_SENTINEL)
                {
                    return tail;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the attempt's stderr tail reaches the host");

        let mut rendered = vec![
            format!("{receipt:?}"),
            format!("{readiness:?}"),
            format!("{:?}", receipt.attempt.observe("any").await),
            format!("{failure:?}"),
            format!("{tail:?}"),
        ];
        let mut member_events = runtime
            .mob_handle()
            .subscribe_agent_events_from(
                &crate::member_comms_id::mob_member_id(identity.as_str()),
                meerkat_core::comms::SessionEventCursor::Earliest,
            )
            .await
            .expect("the member's retained events")
            .stream;
        while let Ok(Some(event)) =
            tokio::time::timeout(Duration::from_millis(500), member_events.next()).await
        {
            rendered.push(serde_json::to_string(&event).expect("member event json"));
            rendered.push(format!("{event:?}"));
        }
        loop {
            match mob_events.try_recv() {
                Ok(event) => {
                    rendered.push(serde_json::to_string(&event).expect("mob event json"));
                    rendered.push(format!("{event:?}"));
                }
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => {}
                Err(_) => break,
            }
        }
        for event in runtime
            .query_mob_events(&EventQuery::default())
            .await
            .expect("the mob event ledger")
        {
            rendered.push(serde_json::to_string(&event).expect("ledger event json"));
        }
        for text in &rendered {
            assert!(
                !text.contains(STDERR_SENTINEL),
                "the server's stderr escaped the host-only tail: {text}"
            );
        }

        view.retire(&identity).await.expect("the identity retires");
        assert_eq!(receipt.attempt.setup_failure().await, None);
        assert_eq!(receipt.attempt.stderr_tail().await, None);
        drop(view);
        let _ = runtime.shutdown().await;
    }

    /// A session owner that records each live attachment and answers
    /// `Busy`, the non-waiting refusal of a member in its turn.
    #[derive(Default)]
    struct BusyAttachOwner(std::sync::Mutex<Vec<(meerkat_core::types::SessionId, String)>>);

    #[async_trait::async_trait]
    impl crate::identity_first::bridge::ControllerPinSource for BusyAttachOwner {
        async fn live_actor(
            &self,
            _session_id: &meerkat_core::types::SessionId,
        ) -> Option<meerkat_session::LiveSessionActorWitness> {
            None
        }

        async fn pin_actor(
            &self,
            _actor: &meerkat_session::LiveSessionActorWitness,
        ) -> Result<meerkat_core::ControllerModelClient, String> {
            Err("not pinned here".to_string())
        }

        async fn try_attach_live_mcp_server(
            &self,
            session_id: &meerkat_core::types::SessionId,
            attachment: meerkat_core::mcp_attachment::LiveMcpAttachment,
        ) -> Result<
            meerkat_core::mcp_attachment::LiveMcpAttachmentReceipt,
            meerkat_core::mcp_attachment::LiveMcpAttachError,
        > {
            self.0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((session_id.clone(), attachment.server.name));
            Err(meerkat_core::mcp_attachment::LiveMcpAttachError::Busy)
        }
    }

    /// The bridge hands the exact session and attachment to its session
    /// owner and returns the owner's answer unchanged (`Busy` here: retry
    /// later); a bridge without a session owner is unsupported.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_bridge_forwards_a_live_mcp_attachment_to_its_session_owner() {
        use crate::identity_first::bridge::SessionBridge as _;
        use meerkat_core::mcp_attachment::LiveMcpAttachError;
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, _identity_runtime) = boot_identity_first_persistent(
            "member-live-mcp-bridge",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
        )
        .await;
        let owner = Arc::new(BusyAttachOwner::default());
        let bridge = crate::identity_first::MobSessionBridge::new(runtime.mob_handle().observer())
            .with_controller_pin_source(owner.clone());
        let session_id = meerkat_core::types::SessionId::new();
        assert_eq!(
            bridge
                .attach_live_mcp_server(&session_id, live_only_attachment())
                .await
                .map(|receipt| receipt.outcome),
            Err(LiveMcpAttachError::Busy)
        );
        assert_eq!(
            *owner
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            [(session_id.clone(), "member-attached".to_string())]
        );
        let ownerless =
            crate::identity_first::MobSessionBridge::new(runtime.mob_handle().observer());
        assert_eq!(
            ownerless
                .attach_live_mcp_server(&session_id, live_only_attachment())
                .await
                .map(|receipt| receipt.outcome),
            Err(LiveMcpAttachError::Unsupported)
        );
    }

    /// A binder that must never be reached: the sends below are refused
    /// before any binding.
    struct UnreachedBinder(std::sync::atomic::AtomicUsize);

    #[async_trait::async_trait]
    impl crate::identity_first::bridge::GovernedInputBinder for UnreachedBinder {
        async fn try_bind(
            &self,
            _context: &crate::identity_first::bridge::GovernedBindContext,
            _input: meerkat_runtime::Input,
        ) -> Result<
            crate::identity_first::bridge::BoundGovernedInput,
            crate::identity_first::bridge::GovernedBindError,
        > {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Err(crate::identity_first::bridge::GovernedBindRefusal::denied("never bound").into())
        }
        fn retain_unresolved(
            &self,
            _settlement: Box<dyn crate::identity_first::bridge::GovernedSettlement>,
            _detail: &str,
        ) {
        }
    }

    /// D67: an identity runtime installed with the gateways' wiring
    /// (`gateway_wiring::identity_mob_handle`) lives inside the composition,
    /// so its services carry no public owner, and dropping the last external
    /// owner lets the idle mob close instead of the installed runtime
    /// holding admission open.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_gateway_installed_identity_runtime_holds_no_public_owner() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime) = boot_identity_first_persistent(
            "gateway-installed-identity",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
        )
        .await;
        let services_handle = identity_runtime
            .runtime_services()
            .mob_handle()
            .expect("the installed services carry the mob handle");
        assert!(
            !services_handle.is_public_owner(),
            "the installed identity runtime's services hold no public owner"
        );
        drop(services_handle);

        let closed = runtime.mob_handle().observer().admission_closed();
        drop(identity_runtime);
        drop(runtime);
        assert!(
            admission_closes(closed).await,
            "dropping the last external owner closes admission"
        );
    }

    /// The weak back-link to an exported identity runtime: it never keeps
    /// the mob publicly owned nor the runtime alive. While the mob is owned,
    /// upgrade returns the owner-bound view over the same runtime, with the
    /// same member lookup and the same governed-send checks; once the
    /// runtime is released and the idle mob closed, upgrade is `None` and
    /// the runtime frees.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_weak_identity_runtime_upgrades_only_while_the_mob_is_owned() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime) = boot_identity_first_persistent(
            "weak-identity-runtime",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
        )
        .await;
        let view = runtime.identity_runtime().expect("identity runtime export");
        let weak = view.downgrade();
        drop(view);

        let upgraded = weak.upgrade().expect("upgrades while the mob is owned");
        assert!(Arc::ptr_eq(upgraded.runtime(), &identity_runtime));
        for alias in ["domain:home", "rt:missing:singleton:0", "not-an-alias"] {
            assert_eq!(
                upgraded.owned_identity_for_member_alias(alias).await,
                identity_runtime
                    .owned_identity_for_member_alias(alias)
                    .await,
                "same member lookup for {alias}"
            );
        }
        let binder = Arc::new(UnreachedBinder(std::sync::atomic::AtomicUsize::new(0)));
        let unknown =
            crate::identity_first::AgentIdentity::parse("unknown:weak-upgrade").expect("identity");
        let send = |view: crate::identity_first::PublicIdentityRuntime| {
            let unknown = unknown.clone();
            let binder: Arc<dyn crate::identity_first::bridge::GovernedInputBinder> =
                binder.clone();
            async move {
                view.send_governed_with_turn_ticket(
                    &unknown,
                    None,
                    meerkat_runtime::Input::Prompt(meerkat_runtime::PromptInput::new("weak", None)),
                    binder,
                )
                .await
                .map(|_| ())
                .map_err(|error| error.to_string())
            }
        };
        let through_weak = send(upgraded.clone()).await;
        let through_owner = send(runtime.identity_runtime().expect("export")).await;
        assert!(through_weak.is_err(), "an unknown identity is refused");
        assert_eq!(through_weak, through_owner, "same governed-send checks");
        assert_eq!(
            binder.0.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "refused before binding"
        );

        let closed = runtime.mob_handle().observer().admission_closed();
        drop(upgraded);
        drop(identity_runtime);
        drop(runtime);
        assert!(
            admission_closes(closed).await,
            "the weak link does not keep the mob publicly owned"
        );
        assert!(weak.upgrade().is_none(), "no owner after the close");
        let freed = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while weak.runtime_strong_count() > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await;
        assert!(
            freed.is_ok(),
            "the weak link keeps no strong reference: the runtime frees ({} left)",
            weak.runtime_strong_count()
        );
    }

    /// D67: `shutdown` shuts the mob down, and a shut-down mob admits no
    /// public owner, so a weak identity runtime link that outlives the
    /// shutdown upgrades to `None` ("`None` once it closed"), even while the
    /// identity runtime itself is still held.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_weak_identity_runtime_does_not_upgrade_after_shutdown() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime) = boot_identity_first_persistent(
            "weak-identity-after-shutdown",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
        )
        .await;
        let weak = runtime
            .identity_runtime()
            .expect("identity runtime export")
            .downgrade();
        assert!(
            weak.upgrade().is_some(),
            "upgrades while the mob admits owners"
        );
        let closed = runtime.mob_handle().observer().admission_closed();

        runtime.shutdown().await;
        assert!(
            weak.runtime_strong_count() > 0,
            "the identity runtime is still held, so only the mob decides"
        );
        assert!(
            weak.upgrade().is_none(),
            "a shut-down mob grants the weak link no public owner"
        );
        assert!(
            closed.borrow().is_some(),
            "the shutdown closed the mob's admission"
        );
        drop(identity_runtime);
    }

    /// D67: the session bridge exported from an identity runtime view is a
    /// public owner. Kept after dropping the view and the runtime, it keeps
    /// the mob owned and stays usable; releasing it lets the idle mob close.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_retained_bridge_export_keeps_the_mob_owned() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (runtime, identity_runtime) = boot_identity_first_persistent(
            "retained-bridge-export",
            &temp.path().join("mob.sqlite3"),
            &temp.path().join("state"),
        )
        .await;
        let bridge = runtime
            .identity_runtime()
            .expect("identity runtime export")
            .bridge()
            .expect("bridge export");
        let closed = runtime.mob_handle().observer().admission_closed();
        drop(identity_runtime);
        drop(runtime);
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        assert!(
            closed.borrow().is_none(),
            "the retained bridge export keeps the mob publicly owned"
        );
        bridge
            .current_member_wires()
            .await
            .expect("the retained bridge export stays usable");
        drop(bridge);
        assert!(
            admission_closes(closed).await,
            "releasing the bridge export lets the idle mob close"
        );
    }

    /// The downstream app's crash loop: an explicit resume that stalls past Meerkat's
    /// patience window is re-joined in-process, and bootstrap completes on
    /// the same runtime instead of shutting down.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stalled_activation_that_later_resumes_completes_bootstrap() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (boot, session_id) =
            restart_before_activation("activation-stall-recovers", &temp).await;
        inject_activation_outcomes(
            &boot.runtime,
            3,
            vec![
                restart_member_activation_stall(),
                restart_member_activation_stall(),
            ],
        )
        .await;
        let identity_runtime = boot.identity_runtime.clone();
        let runtime = boot.activate().await;
        assert_eq!(
            runtime.mob_handle().status().await.expect("mob status"),
            meerkat_mob::MobState::Running,
            "the re-joined resume lifted the mob"
        );
        let revived = commit_restart_member_turn(&identity_runtime, "after restart").await;
        assert_eq!(revived, session_id, "the restore resumed the same session");
        runtime.shutdown().await;
    }

    /// K consecutive stalls at the same member and stage still fail the
    /// bootstrap, and the runtime is shut down as before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn consecutive_activation_stalls_at_one_point_fail_bootstrap() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (boot, _) = restart_before_activation("activation-stall-exhausts", &temp).await;
        inject_activation_outcomes(
            &boot.runtime,
            2,
            vec![
                restart_member_activation_stall(),
                restart_member_activation_stall(),
            ],
        )
        .await;
        let PersistentBootBeforeActivation {
            mut runtime,
            context,
            roster,
            ..
        } = boot;
        let error = runtime
            .install_and_bootstrap_identity_first_context(context, &roster)
            .await
            .expect_err("K consecutive stalls exhaust the activation");
        assert!(
            matches!(
                &error,
                crate::identity_first::IdentityRuntimeError::Internal(message)
                    if message.starts_with("activating the prepared mob")
            ),
            "{error:?}"
        );
        assert_ne!(
            runtime.mob_handle().status_observation_snapshot(),
            meerkat_mob::MobState::Running,
            "the failed activation never lifted the mob"
        );
        assert!(
            runtime
                .default_mob()
                .pending_mob_activation
                .lock()
                .await
                .is_none(),
            "the obligation was consumed, not re-staged"
        );
    }

    /// Any other activation error stays fatal on the first attempt: the
    /// queued stall behind it is never reached.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_non_stall_activation_error_fails_bootstrap_immediately() {
        let temp = tempfile::tempdir().expect("temp dir");
        let (boot, _) = restart_before_activation("activation-error-fatal", &temp).await;
        inject_activation_outcomes(
            &boot.runtime,
            10,
            vec![
                meerkat_mob::MobError::Internal("injected activation failure".to_string()),
                restart_member_activation_stall(),
            ],
        )
        .await;
        let PersistentBootBeforeActivation {
            mut runtime,
            context,
            roster,
            ..
        } = boot;
        let error = runtime
            .install_and_bootstrap_identity_first_context(context, &roster)
            .await
            .expect_err("a non-stall activation error is fatal");
        assert!(
            matches!(
                &error,
                crate::identity_first::IdentityRuntimeError::Internal(message)
                    if message.contains("injected activation failure")
            ),
            "{error:?}"
        );
    }

    /// Discard the member's live actor, as a durability or lifecycle path
    /// does; the member keeps its binding and the next send revives a
    /// successor actor for the same session.
    async fn discard_restart_member_actor(
        runtime: &UnifiedRuntime,
        session_id: &meerkat_core::types::SessionId,
    ) {
        let service = runtime
            .mob_runtime()
            .session_service()
            .cloned()
            .expect("persistent runtime has a session service");
        meerkat_mob::MobSessionService::discard_live_session(service.as_ref(), session_id)
            .await
            .expect("discard the live actor");
    }

    /// A same-binding successor actor: the predecessor's stream is attached,
    /// its run is still unread when the actor is discarded, and a successor
    /// for the same session and binding atoms runs to completion. The
    /// successor is subscribed only after the predecessor's stream has
    /// drained and closed, so every predecessor event reaches the console
    /// before the successor's first, the successor's replay still starts at
    /// its own `run_started`, its sequence continues the predecessor's, and
    /// each run's frames carry their own run's lineage.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn same_binding_successor_attaches_only_after_its_predecessor_drained() {
        let mob_id = "console-replay-successor";
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");
        let (first, first_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        let session_id = commit_restart_member_turn(&first_identity, "before restart").await;
        first.shutdown().await;

        let boot = boot_persistent_before_activation(mob_id, &mob_path, &state_root).await;
        let ingress = boot.runtime.install_test_event_ingress().await;
        let identity_runtime = boot.identity_runtime.clone();
        let runtime = boot.activate().await;
        // The restart left the member Dormant (meerkat-mob
        // `runtime/boot_plan.rs`: a fresh process materializes no member
        // without recovery work), so no actor exists to attach to. Wake it:
        // the woken actor is the predecessor this row drains.
        identity_runtime
            .materialize(
                &crate::identity_first::AgentIdentity::parse(RESTART_MEMBER).expect("identity"),
            )
            .await
            .expect("wake the restored member");
        let handle = runtime.mob_handle();
        let key = restart_member_key(&restart_member_entry(&handle).await, mob_id);
        let mut forwarder = DrivenForwarder::new();
        forwarder.reconcile(&handle, &None).await;
        let predecessor = forwarder
            .tracked
            .current
            .get(&key)
            .map(|attachment| attachment.generation)
            .expect("the revived actor's stream attached");

        commit_restart_member_turn(&identity_runtime, "predecessor run").await;
        discard_restart_member_actor(&runtime, &session_id).await;
        commit_restart_member_turn(&identity_runtime, "successor run").await;
        assert_eq!(
            restart_member_key(&restart_member_entry(&handle).await, mob_id),
            key,
            "the successor kept the binding atoms"
        );

        forwarder.reconcile(&handle, &None).await;
        assert_eq!(
            forwarder
                .tracked
                .current
                .get(&key)
                .map(|attachment| attachment.generation),
            Some(predecessor),
            "the predecessor's stream still serves the binding; the successor waits"
        );
        assert_eq!(forwarder.streams.len(), 1);

        let steps = forwarder.forward_terminals(&runtime, &ingress, 2).await;
        let close = steps
            .iter()
            .position(|step| matches!(step, ForwarderStep::Closed { .. }))
            .expect("the predecessor's stream closed");
        assert!(matches!(
            steps[close],
            ForwarderStep::Closed { generation, served: true } if generation == predecessor
        ));
        let events = |steps: &[ForwarderStep]| -> Vec<(u64, &'static str)> {
            steps
                .iter()
                .filter_map(|step| match step {
                    ForwarderStep::Event(envelope) => Some((
                        envelope.seq,
                        meerkat_core::event::agent_event_type(&envelope.payload),
                    )),
                    ForwarderStep::Closed { .. } | ForwarderStep::Abandoned { .. } => None,
                })
                .collect()
        };
        let (before, after) = (events(&steps[..close]), events(&steps[close + 1..]));
        assert_eq!(before.first(), Some(&(1, "run_started")), "{before:?}");
        assert_eq!(
            before.last().map(|event| event.1),
            Some("run_completed"),
            "{before:?}"
        );
        let predecessor_tail = before.last().map_or(0, |event| event.0);
        assert_eq!(
            after.first().map(|event| event.1),
            Some("run_started"),
            "{after:?}"
        );
        assert!(
            after
                .first()
                .is_some_and(|event| event.0 > predecessor_tail),
            "the successor's sequence continues the predecessor's: {after:?}"
        );
        assert_eq!(
            after.last().map(|event| event.1),
            Some("run_completed"),
            "{after:?}"
        );
        assert!(
            forwarder
                .tracked
                .current
                .get(&key)
                .is_some_and(
                    |attachment| attachment.generation != predecessor && attachment.actor.is_some()
                ),
            "the successor's stream serves the binding now"
        );

        let timeline = session_timeline(&runtime, &session_id).await;
        let second_start = timeline
            .iter()
            .rposition(|frame| frame.event_type == "run_started")
            .expect("successor run_started");
        assert_one_attributed_run(&timeline[..second_start], "predecessor run");
        assert_one_attributed_run(&timeline[second_start..], "successor run");
        assert_ne!(
            timeline[0].data.get("run_id"),
            timeline[second_start].data.get("run_id")
        );

        runtime.shutdown().await;
    }

    /// A member of a running, admitting mob whose subscribe fails keeps the
    /// transient handling: the first-failure warning, a retry deadline, and
    /// the failure counted toward the stream-loss threshold.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn reconcile_keeps_the_warning_backoff_and_count_for_a_running_mobs_member() {
        let mob_id = "console-running-failure";
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");
        let (first, first_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        let session_id = commit_restart_member_turn(&first_identity, "before restart").await;
        first.shutdown().await;

        let boot = boot_persistent_before_activation(mob_id, &mob_path, &state_root).await;
        let _ingress = boot.runtime.install_test_event_ingress().await;
        let identity_runtime = boot.identity_runtime.clone();
        let runtime = boot.activate().await;
        let handle = runtime.mob_handle();
        let key = restart_member_key(&restart_member_entry(&handle).await, mob_id);
        commit_restart_member_turn(&identity_runtime, "revoked run").await;
        discard_restart_member_actor(&runtime, &session_id).await;
        assert_eq!(handle.status_observation_snapshot(), MobState::Running);
        assert!(handle.admission_closed().borrow().is_none());

        let writer = CaptureWriter::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(writer.clone())
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .finish();
        // A second registered dispatcher keeps callsite interest computed for
        // every dispatcher, so a callsite another test's thread reached first
        // still records here.
        let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        let guard = tracing::subscriber::set_default(subscriber);
        let mut forwarder = DrivenForwarder::new();
        forwarder.reconcile(&handle, &None).await;
        drop(guard);
        let logged = writer.contents();

        let backoff = forwarder
            .subscribe_failures
            .get(&key)
            .expect("the failed subscription is held");
        assert!(backoff.next_attempt.is_some(), "a retry is scheduled");
        assert_eq!(
            backoff.consecutive_failures, 1,
            "the failure counts toward the stream-loss threshold"
        );
        assert!(
            logged.contains("failed to subscribe; will retry with backoff"),
            "{logged}"
        );

        runtime.shutdown().await;
    }

    /// An actor discarded before the forwarder attached is never attached:
    /// no stream is attributed to the member from a revoked actor. The
    /// successor actor's stream attaches next, from its own first event.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn discarded_actor_is_never_attributed_and_its_successor_attaches_from_its_first_event() {
        let mob_id = "console-replay-discarded";
        let temp = tempfile::tempdir().expect("temp dir");
        let mob_path = temp.path().join("mob.sqlite3");
        let state_root = temp.path().join("state");
        let (first, first_identity) =
            boot_identity_first_persistent(mob_id, &mob_path, &state_root).await;
        let session_id = commit_restart_member_turn(&first_identity, "before restart").await;
        first.shutdown().await;

        let boot = boot_persistent_before_activation(mob_id, &mob_path, &state_root).await;
        let ingress = boot.runtime.install_test_event_ingress().await;
        let identity_runtime = boot.identity_runtime.clone();
        let runtime = boot.activate().await;
        let handle = runtime.mob_handle();
        let key = restart_member_key(&restart_member_entry(&handle).await, mob_id);
        commit_restart_member_turn(&identity_runtime, "revoked run").await;
        discard_restart_member_actor(&runtime, &session_id).await;

        let mut forwarder = DrivenForwarder::new();
        forwarder.reconcile(&handle, &None).await;
        assert!(
            forwarder.tracked.current.is_empty(),
            "nothing is attached from a revoked actor, and no actor serves the session"
        );
        assert!(forwarder.subscribe_failures.contains_key(&key));

        commit_restart_member_turn(&identity_runtime, "successor run").await;
        // The backoff lapses.
        forwarder
            .subscribe_failures
            .get_mut(&key)
            .expect("parked member")
            .next_attempt = Some(tokio::time::Instant::now());
        forwarder.reconcile(&handle, &None).await;
        assert!(
            forwarder
                .tracked
                .current
                .get(&key)
                .is_some_and(|attachment| attachment.actor.is_some()),
            "the successor's stream attached"
        );
        forwarder.forward_terminals(&runtime, &ingress, 1).await;
        assert_one_attributed_run(
            &session_timeline(&runtime, &session_id).await,
            "successor run",
        );

        runtime.shutdown().await;
    }

    /// A superseded stream's close carries its own generation, so it never
    /// untracks the stream that serves its key now.
    #[tokio::test]
    async fn stale_close_never_untracks_the_stream_serving_its_key() {
        let key = TrackedAgentEventStream {
            mob_id: "stale-close".to_string(),
            durable_identity: None,
            member_identity: AgentIdentity::from("worker"),
            runtime_id: AgentRuntimeId::new(AgentIdentity::from("worker"), Generation::new(0)),
            fence_token: FenceToken::new(1),
        };
        let mut streams: SelectAll<TaggedAgentEventStream> = SelectAll::new();
        let superseded = attach_member_event_stream(
            &mut streams,
            key.clone(),
            ProfileName::from("worker"),
            Box::pin(futures::stream::empty()),
            None,
            None,
            None,
        );
        let superseded_generation = superseded.generation;
        let serving = attach_member_event_stream(
            &mut streams,
            key.clone(),
            ProfileName::from("worker"),
            Box::pin(futures::stream::pending()),
            None,
            None,
            None,
        );
        let serving_generation = serving.generation;
        let mut tracked = AttachedStreams::default();
        tracked.current.insert(key.clone(), serving);

        let Some(ForwardedAgentEvent::Closed(closed_key, generation)) = streams.next().await else {
            panic!("the superseded stream closes");
        };
        assert_eq!(
            (closed_key.clone(), generation),
            (key.clone(), superseded_generation)
        );
        assert!(!tracked.close(&closed_key, generation));
        assert_eq!(
            tracked
                .current
                .get(&key)
                .map(|attachment| attachment.generation),
            Some(serving_generation)
        );
        assert!(tracked.close(&key, serving_generation));
        assert!(tracked.current.is_empty());
    }

    /// Child mobs are built on the agent mob tools' session service: a
    /// child-mob member's first run, finished before any forwarder attached,
    /// is replayed under the child mob.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn child_mob_members_first_run_is_replayed_under_the_child_mob() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let (mob_runtime, _) = mob_with_idle_worker("console-replay-parent", &temp_dir).await;
        let state = mob_runtime
            .agent_mob_mcp_state()
            .expect("stock constructor installs agent mob tools");
        let child_definition = meerkat_mob::MobDefinition::from_toml(
            "[mob]\nid = \"console-replay-child\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\
             external_addressable = true\n\n[profiles.worker.tools]\ncomms = true\n",
        )
        .expect("child mob definition");
        state
            .mob_create_definition(child_definition)
            .await
            .expect("create child mob");
        let child = Box::pin(state.mob_handles_snapshot())
            .await
            .expect("managed mobs")
            .into_iter()
            .find(|(mob_id, _)| mob_id.as_str() == "console-replay-child")
            .map(|(_, handle)| handle)
            .expect("child mob handle");
        let mut member = SpawnMemberSpec::new(
            ProfileName::from("worker"),
            AgentIdentity::from(IDLE_WORKER),
        );
        member.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
        child
            .ensure_member(member)
            .await
            .expect("seat child worker");
        run_worker_turn(&child, "child probe").await;

        let mut forwarder = DrivenForwarder::new();
        forwarder
            .reconcile(&mob_runtime.handle(), &Some(state))
            .await;
        let ForwardedAgentEvent::Event(event, _) = forwarder.next().await else {
            panic!("the child stream yields its first run");
        };
        let (runtime_id, _, _, envelope, _, _) = *event;
        assert!(matches!(envelope.payload, AgentEvent::RunStarted { .. }));
        assert_eq!(envelope.seq, 1);
        assert!(
            forwarder
                .tracked
                .current
                .keys()
                .any(|key| key.mob_id == "console-replay-child"
                    && key.runtime_id == runtime_id
                    && forwarder.tracked.current[key].actor.is_some()),
            "attributed to the child mob's member, with its actor"
        );

        drop(forwarder);
        let _ = mob_runtime.handle().shutdown().await;
    }

    /// The drain deadline bounds how long a revoked predecessor holds back
    /// its member. The predecessor actor's stream is attached, then the
    /// member is respawned (new binding, new session) and its successor runs
    /// to completion. The predecessor's stream is kept open past
    /// its actor's revocation, as it stays when the actor's task never exits
    /// (a turn stuck in a tool or provider call that a discard does not
    /// interrupt, or a teardown that parks); in-process, meerkat's retire
    /// otherwise closes it at once. The successor is held while the
    /// predecessor may still drain. Once the predecessor has held it for the
    /// deadline (the test moves the hold's clock instead of waiting), the
    /// predecessor's stream is cut off with an explicit `stream_truncated`
    /// gap, and only then does the successor attach, replaying from its own
    /// `run_started` (seq 1) through its terminal.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn stuck_predecessor_is_cut_off_at_its_drain_deadline() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let (mob_runtime, _) =
            mob_with_idle_worker("console-replay-stuck-predecessor", &temp_dir).await;
        let handle = mob_runtime.handle();
        let module_runtime = std::thread::spawn(|| {
            start_meta_runtime_with_options(
                MetaConfig {
                    modules: vec![],
                    discovery: crate::types::DiscoverySpec {
                        namespace: "console-replay-stuck-predecessor".to_string(),
                        modules: vec![],
                    },
                    pre_spawn: vec![],
                },
                Vec::new(),
                Duration::from_secs(2),
                RuntimeOptions::default(),
            )
        })
        .join()
        .expect("module runtime thread")
        .expect("module runtime");
        let runtime = UnifiedRuntime::from_parts(
            mob_runtime,
            module_runtime,
            Arc::new(InMemoryMetadataStore::new()),
            mob_entries::MobEntries::new(),
        )
        .await;
        let ingress = runtime.install_test_event_ingress().await;
        // This test drives the forwarder's steps itself, from a fresh actor
        // the exited forwarder never saw.
        handle
            .respawn(AgentIdentity::from(IDLE_WORKER), None)
            .await
            .expect("respawn onto a fresh actor");
        let predecessor_session = handle
            .resolve_bridge_session_id(&AgentIdentity::from(IDLE_WORKER))
            .await
            .expect("predecessor session");
        let entry = handle
            .list_members_including_retiring()
            .await
            .into_iter()
            .find(|entry| entry.agent_identity == IDLE_WORKER)
            .expect("worker roster entry");
        let predecessor_key = restart_member_key(&entry, handle.mob_id().as_str());
        let subscription = handle
            .subscribe_agent_events_from(
                &AgentIdentity::from(IDLE_WORKER),
                meerkat_core::comms::SessionEventCursor::Earliest,
            )
            .await
            .expect("subscribe to the fresh actor");
        assert!(subscription.actor.is_some(), "the fresh actor is named");
        let mut forwarder = DrivenForwarder::new();
        let attachment = attach_member_event_stream(
            &mut forwarder.streams,
            predecessor_key.clone(),
            entry.role.clone(),
            Box::pin(subscription.stream.chain(futures::stream::pending())),
            subscription.actor,
            subscription.epoch,
            None,
        );
        let predecessor = attachment.generation;
        forwarder
            .tracked
            .current
            .insert(predecessor_key.clone(), attachment);
        run_worker_turn(&handle, "predecessor run").await;
        forwarder.forward_terminals(&runtime, &ingress, 1).await;

        handle
            .respawn(AgentIdentity::from(IDLE_WORKER), None)
            .await
            .expect("respawn the member");
        let successor_session = handle
            .resolve_bridge_session_id(&AgentIdentity::from(IDLE_WORKER))
            .await
            .expect("successor session");
        assert_ne!(successor_session, predecessor_session);
        run_worker_turn(&handle, "successor run").await;

        forwarder.reconcile(&handle, &None).await;
        assert!(
            forwarder.tracked.current.is_empty(),
            "the successor's new binding waits for the predecessor"
        );
        let held_since = forwarder
            .tracked
            .departed
            .get(&predecessor)
            .filter(|departed| !departed.actor.is_live())
            .and_then(|departed| departed.attachment.held_since)
            .expect("the revoked predecessor is draining, and its hold is recorded");
        assert_eq!(
            earliest_reconcile_deadline(&forwarder.subscribe_failures, &forwarder.tracked),
            Some(held_since + PREDECESSOR_DRAIN_DEADLINE),
            "the forwarder wakes itself at the drain deadline"
        );
        forwarder.reconcile(&handle, &None).await;
        assert!(
            forwarder.tracked.current.is_empty(),
            "the successor still waits before the deadline"
        );
        {
            use futures::FutureExt;
            assert!(
                forwarder.streams.next().now_or_never().is_none(),
                "the predecessor's stream is still open"
            );
        }

        // The deadline passes.
        forwarder
            .tracked
            .departed
            .get_mut(&predecessor)
            .expect("draining predecessor")
            .attachment
            .held_since = Some(held_since - PREDECESSOR_DRAIN_DEADLINE);
        forwarder.reconcile(&handle, &None).await;
        assert!(
            forwarder.tracked.current.is_empty(),
            "the successor attaches only after the gap marker went out"
        );

        let steps = forwarder.forward_terminals(&runtime, &ingress, 1).await;
        assert!(
            matches!(
                steps.as_slice(),
                [
                    ForwarderStep::Abandoned { generation: abandoned },
                    ForwarderStep::Closed { generation: closed, served: false },
                    ..
                ] if *abandoned == predecessor && *closed == predecessor
            ),
            "the predecessor is cut off first: {steps:?}"
        );
        let successor_events: Vec<(u64, &'static str)> = steps[2..]
            .iter()
            .filter_map(|step| match step {
                ForwarderStep::Event(envelope) => Some((
                    envelope.seq,
                    meerkat_core::event::agent_event_type(&envelope.payload),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(successor_events.first(), Some(&(1, "run_started")));
        assert_eq!(
            successor_events.last().map(|event| event.1),
            Some("run_completed")
        );
        let successor_key = forwarder
            .tracked
            .current
            .keys()
            .next()
            .expect("the successor's stream serves its binding")
            .clone();
        assert_ne!(successor_key, predecessor_key);

        let replay = runtime
            .console_events()
            .replay_all(None)
            .await
            .expect("console replay");
        let gap = replay
            .iter()
            .position(|frame| frame.event_type == "stream_truncated")
            .expect("the gap is on the console timeline");
        assert_eq!(
            replay[gap].data["reason"]["kind"],
            json!("predecessor_stream_abandoned")
        );
        assert_eq!(replay[gap].data["session_id"], json!(predecessor_session));
        let session_frames = |session: &meerkat_core::types::SessionId| {
            replay
                .iter()
                .enumerate()
                .filter(|(_, frame)| frame.data.get("session_id") == Some(&json!(session)))
                .filter(|(_, frame)| frame.event_type != "stream_truncated")
                .map(|(index, frame)| (index, frame.clone()))
                .collect::<Vec<_>>()
        };
        let predecessor_frames = session_frames(&predecessor_session);
        let successor_frames = session_frames(&successor_session);
        assert!(predecessor_frames.iter().all(|(index, _)| *index < gap));
        assert!(
            successor_frames.iter().all(|(index, _)| *index > gap),
            "every successor frame follows the gap"
        );
        let frames = |indexed: Vec<(
            usize,
            crate::console_contracts::ConsoleIdentityEventEnvelope,
        )>| {
            indexed
                .into_iter()
                .map(|(_, frame)| frame)
                .collect::<Vec<_>>()
        };
        assert_one_attributed_run(&frames(predecessor_frames), "predecessor run");
        assert_one_attributed_run(&frames(successor_frames), "successor run");

        runtime.shutdown().await;
    }

    /// A departed stream whose actor is still live but serves a different
    /// session than the member is bound to now is a predecessor too (a
    /// rebind that landed before the old actor's revocation): it holds the
    /// member back, until its drain deadline cuts it off. On the member's
    /// current session the same stream is a re-key candidate instead.
    #[tokio::test]
    async fn departed_live_actor_on_another_session_drains_until_its_deadline() {
        let dir = tempfile::tempdir().expect("temp dir");
        let raw = Arc::new(meerkat::build_ephemeral_service(
            meerkat::AgentFactory::new(dir.path()),
            meerkat::Config::default(),
            16,
        )) as Arc<dyn meerkat_mob::MobSessionService>;
        let request = meerkat_core::service::CreateSessionRequest {
            model: "gpt-5.5".to_string(),
            prompt: meerkat_core::ContentInput::Text("probe".to_string()),
            system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(meerkat_core::service::SessionBuildOptions {
                llm_client_override: Some(meerkat::encode_llm_client_override_for_service(
                    Arc::new(meerkat_client::TestClient::default()),
                )),
                ..Default::default()
            }),
            labels: None,
            injected_context: Vec::new(),
        };
        let old_session = raw
            .create_session(request)
            .await
            .expect("deferred create")
            .session_id;
        let actor = raw
            .subscribe_agent_session_events_from(
                &old_session,
                meerkat_core::comms::SessionEventCursor::Live,
            )
            .await
            .expect("subscribe")
            .actor
            .expect("the ephemeral service names its actor");
        let new_session = meerkat_core::types::SessionId::new();
        let key = TrackedAgentEventStream {
            mob_id: "departed-other-session".to_string(),
            durable_identity: None,
            member_identity: AgentIdentity::from("worker"),
            runtime_id: AgentRuntimeId::new(AgentIdentity::from("worker"), Generation::new(0)),
            fence_token: FenceToken::new(1),
        };
        let owner = MemberStreamOwner::of(&key);
        let mut streams: SelectAll<TaggedAgentEventStream> = SelectAll::new();
        let attachment = attach_member_event_stream(
            &mut streams,
            key.clone(),
            ProfileName::from("worker"),
            Box::pin(futures::stream::pending()),
            Some(actor),
            None,
            None,
        );
        let generation = attachment.generation;
        let mut tracked = AttachedStreams::default();
        tracked.current.insert(key.clone(), attachment);
        tracked.depart(&key, false);

        let now = tokio::time::Instant::now();
        assert!(!tracked.predecessor_draining(&owner, Some(&old_session), now));
        assert_eq!(
            tracked.live_departed_for(&owner, &old_session),
            Some(generation)
        );
        assert!(tracked.predecessor_draining(&owner, Some(&new_session), now));
        assert_eq!(
            tracked.earliest_drain_deadline(),
            Some(now + PREDECESSOR_DRAIN_DEADLINE)
        );

        assert!(tracked.predecessor_draining(
            &owner,
            Some(&new_session),
            now + PREDECESSOR_DRAIN_DEADLINE
        ));
        assert_eq!(tracked.earliest_drain_deadline(), None, "cut off");
        let Some(ForwardedAgentEvent::Abandoned {
            session_id,
            generation: abandoned,
            ..
        }) = streams.next().await
        else {
            panic!("the cut-off stream reports its gap first");
        };
        assert_eq!((session_id, abandoned), (old_session, generation));
        let Some(ForwardedAgentEvent::Closed(closed_key, closed)) = streams.next().await else {
            panic!("then closes");
        };
        assert!(!tracked.close(&closed_key, closed));
        assert!(!tracked.predecessor_draining(&owner, Some(&new_session), now));
    }

    /// The marker of a cut-off stream is filed with the mob its stream was
    /// attached to, as the stream's events are: it is kept at that mob's
    /// incarnation, whatever mob the forwarder's last pass followed under
    /// the id. A mob created under the id of the stream's mob is not
    /// answered the earlier mob's marker, and a marker whose mob no pass
    /// follows any more is still its mob's.
    #[tokio::test]
    async fn a_cut_off_streams_marker_is_filed_with_the_mob_its_stream_was_attached_to() {
        let dir = tempfile::tempdir().expect("temp dir");
        let raw = Arc::new(meerkat::build_ephemeral_service(
            meerkat::AgentFactory::new(dir.path()),
            meerkat::Config::default(),
            16,
        )) as Arc<dyn meerkat_mob::MobSessionService>;
        let request = meerkat_core::service::CreateSessionRequest {
            model: "gpt-5.5".to_string(),
            prompt: meerkat_core::ContentInput::Text("probe".to_string()),
            system_prompt: meerkat_core::config::SystemPromptOverride::Inherit,
            max_tokens: None,
            event_tx: None,
            initial_turn: meerkat_core::service::InitialTurnPolicy::Defer,
            deferred_prompt_policy: meerkat_core::service::DeferredPromptPolicy::Discard,
            build: Some(meerkat_core::service::SessionBuildOptions {
                llm_client_override: Some(meerkat::encode_llm_client_override_for_service(
                    Arc::new(meerkat_client::TestClient::default()),
                )),
                ..Default::default()
            }),
            labels: None,
            injected_context: Vec::new(),
        };
        let session = raw
            .create_session(request)
            .await
            .expect("deferred create")
            .session_id;
        let actor = raw
            .subscribe_agent_session_events_from(
                &session,
                meerkat_core::comms::SessionEventCursor::Live,
            )
            .await
            .expect("subscribe")
            .actor
            .expect("the ephemeral service names its actor");
        let mob_id = MobId::from("a-mob-id-used-again");
        let of_the_earlier_mob = meerkat_core::service::MobIncarnationId::mint();
        let key = TrackedAgentEventStream {
            mob_id: mob_id.to_string(),
            durable_identity: None,
            member_identity: AgentIdentity::from("worker"),
            runtime_id: AgentRuntimeId::new(AgentIdentity::from("worker"), Generation::new(0)),
            fence_token: FenceToken::new(1),
        };
        let mut streams: SelectAll<TaggedAgentEventStream> = SelectAll::new();
        let attachment = attach_member_event_stream(
            &mut streams,
            key,
            ProfileName::from("worker"),
            Box::pin(futures::stream::pending()),
            Some(actor),
            None,
            None,
        );
        lock_attribution(&attachment.attribution).mob_incarnation = Some(of_the_earlier_mob);
        attachment.abort.abort();
        let cut_off = streams
            .next()
            .await
            .expect("the cut-off stream reports its gap");
        assert!(
            matches!(cut_off, ForwardedAgentEvent::Abandoned { .. }),
            "the cut-off stream reports its gap first"
        );

        // The mob of the id is a mob a request can name; what the passes
        // read of its incarnation is not the marker's to take.
        let mut selections = EventSelections::new(std::sync::Weak::new());
        selections
            .by_mob
            .insert(mob_id.to_string(), EventSelection::HostMob(mob_id.clone()));
        let marker = selections
            .gap_marker_of(cut_off)
            .expect("the marker of the cut-off stream");
        assert_eq!(marker.selection, EventSelection::HostMob(mob_id));
        assert_eq!(
            marker.mob_incarnation,
            Some(of_the_earlier_mob),
            "the marker of a cut-off stream is not filed with the mob its stream was attached to"
        );
    }

    /// The identity runtime attached to a mob serves that mob's members
    /// only: a member of another mob that carries a registered identity's
    /// label is not one of its members, and neither is a member without the
    /// label, with a label it has not registered, or of a mob with no
    /// identity runtime attached.
    #[tokio::test]
    async fn a_member_of_another_mob_is_not_a_member_of_this_mob_s_identity_runtime() {
        let identity_runtime = Arc::new(crate::identity_first::IdentityRuntime::new(
            crate::identity_first::IdentityRuntimeConfig {
                continuity_store: Arc::new(
                    crate::identity_first::LocalContinuityStore::in_memory()
                        .expect("continuity store"),
                ),
                lease_provider: Arc::new(crate::identity_first::LocalLeaseProvider::new()),
                runtime_instance_id: "identity-plane".to_string(),
                has_runtime_store: true,
                durability_policy: crate::identity_first::DurabilityPolicy::SyncWriteThrough,
                bridge: None,
                default_timeout: None,
            },
        ));
        identity_runtime
            .register(crate::identity_first::DurableAgentSpec {
                identity: crate::identity_first::AgentIdentity::parse("domain:planner")
                    .expect("identity"),
                profile: meerkat_mob::ProfileName::from("general"),
                addressability: crate::identity_first::AgentAddressability::Addressable,
                display_name: None,
                labels: BTreeMap::new(),
                context: None,
                additional_instructions: Vec::new(),
                initial_message: None,
                runtime_mode_override: None,
                backend: None,
                binding: None,
                placement: None,
            })
            .await
            .expect("the identity registers");
        // The identity plane of the mob "launch-mob".
        let attached = crate::mob_handle_runtime::MobIdentityPlane::new(
            "launch-mob",
            Arc::new(std::sync::RwLock::new(Some(identity_runtime))),
        );
        let detached = crate::mob_handle_runtime::MobIdentityPlane::detached("launch-mob");

        assert!(
            identity_member_registered("launch-mob", Some("domain:planner"), Some(&attached)).await
        );
        assert!(
            !identity_member_registered("another-mob", Some("domain:planner"), Some(&attached))
                .await,
            "another mob's member"
        );
        assert!(
            !identity_member_registered("launch-mob", Some("domain:stranger"), Some(&attached))
                .await,
            "an identity the runtime has not registered"
        );
        assert!(
            !identity_member_registered("launch-mob", None, Some(&attached)).await,
            "a member without the label"
        );
        assert!(
            !identity_member_registered("launch-mob", Some("domain:planner"), Some(&detached))
                .await,
            "no identity runtime attached"
        );
        assert!(
            !identity_member_registered("launch-mob", Some("domain:planner"), None).await,
            "no identity plane"
        );
    }
}
