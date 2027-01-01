//! Shared composition-root scaffolding for the two gateway binaries
//! (simplification item 10, "unify gateway composition roots").
//!
//! # Charter, and how it differs from [`crate::gateway_wiring`]
//!
//! [`crate::gateway_wiring`] owns ONE thing: opening the identity substrate
//! (continuity store + lease provider) so both gateways get the same durable
//! identity semantics. That module is deliberately narrow.
//!
//! This module owns the COMPOSITION ROOT itself: the process-level boot
//! scaffolding a gateway binary performs, in order, around the runtime it
//! builds. Five bands live here:
//!
//! 1. The boot preamble - things done before any runtime exists (tokio
//!    runtime, tracing subscriber, argv parsing).
//! 2. Explicit compatibility-profile declarations. The two binaries retain
//!    their existing wire/config shapes, but those differences can no longer
//!    be mistaken for independent composition authority.
//! 3. A type-state runtime root - prepare, bootstrap, profile enrichment,
//!    activate - which is the only gateway path into `UnifiedRuntime`.
//! 4. Post-bootstrap surface attachment that both binaries perform with
//!    identical observable behaviour (the schedule firing host).
//! 5. Loopback HTTP admission and ordered cooperative shutdown. HTTP stops
//!    first, profile-owned drains quiesce second, runtime authority cleanup
//!    completes third, and registry/process cleanup is last.
//!
//! The rule for adding to this module: a seam belongs here when BOTH
//! binaries must do it and the observable behaviour (log strings, ordering,
//! error posture) is already identical. Substrate construction belongs in
//! `gateway_wiring`; if a seam here starts opening stores, it has forked the
//! charter and should move.
//!
//! # Compatibility differences intentionally retained
//!
//! This is the structural history the item asks for. Every claim below was
//! read off the source in this tree, and is cited BY SYMBOL, never by line
//! number: both binaries are under active edit, and a line-numbered survey
//! decays into a survey that sends its reader to the wrong place while still
//! looking authoritative.
//!
//! The former roots are `run` in `src/bin/meta_gateway.rs` and
//! `run_persistent_inner` in `src/rpc_gateway.rs`. They now translate
//! their compatibility inputs into [`GatewayRuntimeBootstrapPlan`] and use
//! [`GatewayComposition`] for runtime and lifecycle ownership.
//!
//! - **Init params.** `meta_gateway` deserializes a typed `InitParams`
//!   struct straight off the TOP LEVEL of `params` (`parse_init_request`).
//!   `rpc_gateway` reads exactly one ad-hoc top-level key
//!   (`params.get("mob_config")`) and routes everything else through
//!   `parse_gateway_runtime_options`, which reads the NESTED
//!   `params.runtime_options` object. These are not merely two different
//!   types: `console_read_only` and `compaction` exist in BOTH vocabularies
//!   at DIFFERENT nesting depths, so converging them is wire-visible to both
//!   SDKs. They also disagree on strictness - `InitParams` derives a plain
//!   `Deserialize` and silently ignores unknown keys, while
//!   `parse_gateway_runtime_options` refuses them ("unsupported
//!   runtime_options fields"). Largest single remaining piece.
//!
//! - **Bootstrap inputs.** The console profile keeps empty events and
//!   default runtime options, and in-memory metadata unless the launch gives
//!   it a metadata store (`GatewayRuntimeBootstrapPlan::with_persistent_metadata`).
//!   The stdio profile keeps its configured options and persistent metadata.
//!   Both flow through the same exact low-level bootstrap call.
//!
//! - **Console log store.** Both gateways keep their console log and their
//!   metadata in the same stores for a persistent launch, in its state
//!   directory: `SqliteConsoleLogStore` (`set_console_log_store`) and
//!   `SqliteMetadataStore`. They differ in the switch: `rpc_gateway` opens
//!   them for a `persistent_state` directory, `meta_gateway` for
//!   `persistent_sessions`. A launch without it keeps both in memory, declared
//!   through `StorageSlotSummary::declared_ephemeral` for the `console` and
//!   the `metadata` slot.
//!
//! - **Identity mechanism.** Two different attachment paths, not two
//!   configurations of one. `meta_gateway` builds an
//!   `IdentityFirstRuntimeContext` and calls
//!   `attach_identity_first_context`, default ON
//!   (`params.identity_first.unwrap_or(true)`). `rpc_gateway` builds a
//!   `crate::rpc::IdentityFirstContext` and threads it through the stdio
//!   dispatcher rather than attaching it to the runtime; it is gated on the
//!   SDK's `has_roster_provider` flag.
//!
//! - **Console identity seam.** Only `meta_gateway` installs one: it calls
//!   `runtime.set_console_identity_roster`. `rpc_gateway` installs none (a
//!   person's operator memory follows the requester of each turn, so no
//!   console seam records who spoke last).
//!
//! - **Memory / steward / gating / job surfaces.** Present only in
//!   `rpc_gateway`: `GatewayMobPurposeSource`, `GatewayMemoryGatingBridge`,
//!   `GatewayMemoryConflictBridge`, the `StewardEngine` slot,
//!   `register_gating_resolution_observer`, `set_memory_panel_store`,
//!   `set_error_hook` and `set_job_health_projection`. `meta_gateway`
//!   wires none of them, so the agent-memory panel, the promotion gate and
//!   the job-health projection are structurally absent from the
//!   console-only gateway.
//!
//! - **Runnable hosts.** `rpc_gateway` composes a `gateway_runnable_host`
//!   from the steward dream plus SDK-declared
//!   `runtime_options.host_runnables`, and warns when they are configured
//!   with no host to run them. `meta_gateway` passes `None` and has no
//!   host-runnable vocabulary at all. This is the one divergence
//!   [`spawn_gateway_schedule_host`] below makes explicit rather than
//!   implicit: it is now a named field, not a hard-coded argument.
//!
//! - **Callback plane.** The stdio compatibility adapter owns `StdioCallbackBridge`,
//!   `DetachedCallbackJobRuntime`, `CallbackToolDispatcher` and
//!   `StdioCallbackAgentBuilder` - ~2,600 lines from the first of those to
//!   the start of `run_persistent`. `meta_gateway` has no callback plane;
//!   it builds agents directly through `FactoryAgentBuilder`. These cannot
//!   converge without the init-param convergence above, because the callback
//!   plane only exists when an SDK host is on the other end of stdin.
//!
//! - **Registry / resume.** `meta_gateway` maintains a cross-process
//!   runtime registry keyed by a config fingerprint and can answer a
//!   launch started with `--resume-from-registry` as
//!   `launch_state: "resumed"` without booting a runtime at all; a launch
//!   without that argument always binds and starts. `rpc_gateway` has no
//!   such concept.
//!
//! Profile-specific enrichment remains explicit between bootstrap and
//! activation. This is the checked seam list, not a closed census:
//! `set_contact_directory`,
//! `set_access_controller`, `set_gateway_peer_keys`,
//! `start_control_listener`, `with_durable_runtime_store`,
//! `with_session_runtime_adapter`, `with_workgraph_service`,
//! `with_workgraph_admission_slot`, `with_workgraph_admission_sidecar`,
//! `with_runtime_archived_terminal_authority`,
//! `with_committed_boundary_recoverer`, `with_runtime_services`,
//! `with_image_generation_machine`, and the direct `spec.runtime_adapter` /
//! `spec.resolved_storage` / `spec.binary_blob_store` /
//! `spec.committed_boundary_recoverer` assignments.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use meerkat::surface::ScheduleHostHandle;
use meerkat::{
    PersistentSessionService, ScheduleRunnableHost, ScheduleService, SessionAgentBuilder,
    WorkGraphService,
};
use meerkat_mob_mcp::MobMcpState;
use meerkat_runtime::MeerkatMachine;

use crate::mob_composition_manifest::CompositionAuthority;
use crate::mob_handle_runtime::MobBootstrapSpec;
use crate::runtime::cross_mob_control::ControlListenAddr;
use crate::runtime::{
    InMemoryMetadataStore, PersistentMetadataStore, RuntimeDecisionState, RuntimeOptions,
};
use crate::schedule_wiring::{
    ScheduleClaimWatchdogConfig, ScheduleFiringHostBinding, ScheduleMobTargetRegistry,
};
use crate::types::{EventEnvelope, MetaConfig, UnifiedEvent};
use crate::unified_runtime::{
    UnifiedRuntime, UnifiedRuntimeBootstrapError, UnifiedRuntimeShutdownReport,
};

// ---------------------------------------------------------------------------
// Compatibility profiles
// ---------------------------------------------------------------------------

/// The two shipped binaries are compatibility profiles over one composition
/// root, not independent runtime assemblers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GatewayCompatibilityProfile {
    /// `meta_gateway`: console/admin HTTP, top-level init params, registry
    /// resume and maintenance verbs.
    ConsoleHttp,
    /// `rpc_gateway --persistent`: SDK stdin JSON-RPC, callbacks and the
    /// private bounded shutdown handshake.
    StdioRpc,
}

/// Wire-visible differences which must remain explicit while the runtime
/// composition and lifecycle are shared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GatewayCompatibilityContract {
    pub top_level_permissive_init: bool,
    pub registry_resume: bool,
    pub post_init_stdin_rpc: bool,
    pub callback_plane: bool,
    pub single_shot: bool,
    pub maintenance_verbs: bool,
}

impl GatewayCompatibilityProfile {
    pub const fn contract(self) -> GatewayCompatibilityContract {
        match self {
            Self::ConsoleHttp => GatewayCompatibilityContract {
                top_level_permissive_init: true,
                registry_resume: true,
                post_init_stdin_rpc: false,
                callback_plane: false,
                single_shot: false,
                maintenance_verbs: true,
            },
            Self::StdioRpc => GatewayCompatibilityContract {
                top_level_permissive_init: false,
                registry_resume: false,
                post_init_stdin_rpc: true,
                callback_plane: true,
                single_shot: true,
                maintenance_verbs: false,
            },
        }
    }
}

// ---------------------------------------------------------------------------
// Typed runtime composition stages
// ---------------------------------------------------------------------------

/// Exact low-level inputs to `UnifiedRuntime::bootstrap_with_options`.
///
/// The console profile uses [`Self::console_http`], which reproduces
/// `UnifiedRuntime::bootstrap` exactly, its metadata in memory, unless the
/// launch gives it a metadata store ([`Self::with_persistent_metadata`]).
/// The stdio profile supplies its existing events, options and metadata
/// authority. Keeping both behind this one call prevents a third bootstrap
/// path without changing either wire schema.
pub struct GatewayRuntimeBootstrapPlan {
    mob_spec: MobBootstrapSpec,
    module_config: MetaConfig,
    module_agent_events: Vec<EventEnvelope<UnifiedEvent>>,
    timeout: Duration,
    runtime_options: RuntimeOptions,
    persistent_metadata: Arc<dyn PersistentMetadataStore>,
    console_allowed_origins: crate::console_listed_gateways::ConsoleAllowedOrigins,
    console_listed_gateways: crate::console_listed_gateways::ConsoleListedGateways,
}

impl GatewayRuntimeBootstrapPlan {
    pub fn console_http(
        mob_spec: MobBootstrapSpec,
        module_config: MetaConfig,
        timeout: Duration,
    ) -> Self {
        Self {
            mob_spec,
            module_config,
            module_agent_events: Vec::new(),
            timeout,
            runtime_options: RuntimeOptions::default(),
            persistent_metadata: Arc::new(InMemoryMetadataStore::new()),
            console_allowed_origins: Default::default(),
            console_listed_gateways: Default::default(),
        }
    }

    /// The plan with the origins of other gateways' Console pages that may
    /// read the launch's Console routes: the launch option
    /// `console_allowed_origins`
    /// ([`crate::console_listed_gateways::ConsoleAllowedOrigins`]). The
    /// console routers the bootstrapped runtime builds answer exactly these
    /// origins cross-origin. A plan that lists none, the default, answers
    /// every request as before.
    pub fn with_console_allowed_origins(
        mut self,
        origins: crate::console_listed_gateways::ConsoleAllowedOrigins,
    ) -> Self {
        self.console_allowed_origins = origins;
        self
    }

    /// The plan with the other gateways the launch's Console page reads:
    /// the `[[gateways]]` tables of its console configuration file
    /// ([`crate::console_listed_gateways::ConsoleListedGateways`]). The
    /// console routers the bootstrapped runtime builds serve the list as the
    /// `gateways` key of the experience document. A plan that lists none,
    /// the default, serves no such key.
    pub fn with_console_listed_gateways(
        mut self,
        gateways: crate::console_listed_gateways::ConsoleListedGateways,
    ) -> Self {
        self.console_listed_gateways = gateways;
        self
    }

    /// The plan with the runtime's metadata kept in `persistent_metadata`
    /// instead of the store it holds now: the metadata store of a launch's
    /// state directory, which `meta_gateway` with persistent sessions gives
    /// the console profile as the stdio profile takes it at
    /// [`Self::stdio_rpc`]. The runtime keeps its console audit log, its
    /// attention list, the gating owner's state, its mob event cursor and
    /// its spawned members' idle-retire opt-ins there, so a store that keeps
    /// them across restarts keeps them across a restart of the gateway.
    ///
    /// A launch that keeps its state across restarts wires two more parts,
    /// as `meta_gateway` does: the state directory's console log, installed
    /// right after the bootstrap (`UnifiedRuntime::set_console_log_store`),
    /// which keeps the console's requests and their threads; and, with an
    /// identity runtime, its identity records in this store
    /// (`gateway_wiring::keep_identity_records_in_runtime_metadata`).
    /// Without the console log, the attention list outlives the requests its
    /// items answer: a restart forgets their threads, and a reply to one of
    /// them is refused as an unknown thread.
    pub fn with_persistent_metadata(
        mut self,
        persistent_metadata: Arc<dyn PersistentMetadataStore>,
    ) -> Self {
        self.persistent_metadata = persistent_metadata;
        self
    }

    pub fn stdio_rpc(
        mob_spec: MobBootstrapSpec,
        module_config: MetaConfig,
        module_agent_events: Vec<EventEnvelope<UnifiedEvent>>,
        timeout: Duration,
        runtime_options: RuntimeOptions,
        persistent_metadata: Arc<dyn PersistentMetadataStore>,
    ) -> Self {
        Self {
            mob_spec,
            module_config,
            module_agent_events,
            timeout,
            runtime_options,
            persistent_metadata,
            console_allowed_origins: Default::default(),
            console_listed_gateways: Default::default(),
        }
    }
}

pub struct PreparedGateway {
    plan: GatewayRuntimeBootstrapPlan,
}

pub struct BootstrappedGateway {
    runtime: UnifiedRuntime,
}

pub struct ActiveGateway {
    runtime: Arc<UnifiedRuntime>,
    event_drain_task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl ActiveGateway {
    async fn stop_event_drain(&self) {
        let task = self.event_drain_task.lock().await.take();
        if let Some(task) = task {
            task.abort();
            let _ = task.await;
        }
    }
}

impl Drop for ActiveGateway {
    fn drop(&mut self) {
        // An error before ordered shutdown must not leave a detached task
        // retaining the runtime and forwarding into abandoned surfaces.
        if let Some(task) = self.event_drain_task.get_mut().take() {
            task.abort();
        }
    }
}

/// Type-state composition root. Profile-specific config parsing and optional
/// seams happen around this root, but runtime bootstrap and process lifecycle
/// have one owner.
pub struct GatewayComposition<State> {
    profile: GatewayCompatibilityProfile,
    state: State,
}

impl GatewayComposition<PreparedGateway> {
    pub fn prepare(
        profile: GatewayCompatibilityProfile,
        plan: GatewayRuntimeBootstrapPlan,
    ) -> Self {
        Self {
            profile,
            state: PreparedGateway { plan },
        }
    }

    pub async fn bootstrap(
        self,
    ) -> Result<GatewayComposition<BootstrappedGateway>, UnifiedRuntimeBootstrapError> {
        let plan = self.state.plan;
        let mut runtime = crate::boxed_future::boxed(|| {
            UnifiedRuntime::bootstrap_with_options(
                plan.mob_spec,
                plan.module_config,
                plan.module_agent_events,
                plan.timeout,
                plan.runtime_options,
                plan.persistent_metadata,
            )
        })
        .await?;
        // What the launch lists for its console: the origins its routes
        // answer cross-origin and the other gateways its page reads. The
        // runtime holds both from here on, before any console router is
        // built.
        runtime.keep_console_listings(plan.console_allowed_origins, plan.console_listed_gateways);
        // The stock gateways keep the gating owner's state in the realm's
        // metadata store across restarts, restored here, before anything
        // can evaluate a gating action.
        runtime.keep_gating_state_in_realm().await;
        Ok(GatewayComposition {
            profile: self.profile,
            state: BootstrappedGateway { runtime },
        })
    }
}

impl GatewayComposition<BootstrappedGateway> {
    pub fn runtime(&self) -> &UnifiedRuntime {
        &self.state.runtime
    }

    pub fn runtime_mut(&mut self) -> &mut UnifiedRuntime {
        &mut self.state.runtime
    }

    /// The bootstrapped runtime as a shared reference, for a driver that shuts
    /// it down without activating it.
    pub(crate) fn into_shared_runtime(self) -> Arc<UnifiedRuntime> {
        Arc::new(self.state.runtime)
    }

    pub fn activate(self) -> GatewayComposition<ActiveGateway> {
        let runtime = Arc::new(self.state.runtime);
        // Both gateways host their own HTTP server instead of calling
        // UnifiedRuntime::serve, so the shared lifecycle owns event draining.
        let event_drain_task = Arc::clone(&runtime).spawn_event_drain_task();
        GatewayComposition {
            profile: self.profile,
            state: ActiveGateway {
                runtime,
                event_drain_task: tokio::sync::Mutex::new(Some(event_drain_task)),
            },
        }
    }
}

impl GatewayComposition<ActiveGateway> {
    pub fn profile(&self) -> GatewayCompatibilityProfile {
        self.profile
    }

    pub fn runtime(&self) -> &Arc<UnifiedRuntime> {
        &self.state.runtime
    }

    /// Stop and join the shared event-drain task. For the persistent driver's
    /// retained cleanup, which shuts the runtime down itself.
    pub(crate) async fn stop_event_drain(&self) {
        self.state.stop_event_drain().await;
    }
}

// ---------------------------------------------------------------------------
// Shared HTTP admission and ordered shutdown
// ---------------------------------------------------------------------------

pub const GATEWAY_HTTP_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
/// Covers every bounded phase inside `UnifiedRuntime::shutdown`, including
/// `RETIRED_SUPERVISOR_JOIN_BUDGET`, `MOB_TERMINAL_SHUTDOWN_BUDGET`,
/// `CHILD_MOB_STAND_DOWN_BUDGET` and `MEMBER_MCP_SETTLEMENT_BUDGET`, so this
/// outer timeout can never cut the runtime off before its per-member mob
/// shutdown report, its child-mob stand-down or its member MCP settlement.
/// Asserted component-by-component in
/// `advertised_shutdown_horizon_covers_every_bounded_gateway_phase`.
pub const GATEWAY_RUNTIME_SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(377);

/// The address a gateway HTTP listener binds when nothing selects another:
/// loopback, ephemeral port. Every shipped release before the `bind` door
/// existed used exactly this, and it is still the default on both binaries.
pub const DEFAULT_GATEWAY_HTTP_LISTEN: SocketAddr =
    SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);

/// The hosts a gateway listener serves, recorded on every request it
/// serves: an open Console answers only requests addressed to one of them.
#[derive(Clone, Debug)]
pub(crate) struct ServedHosts {
    listen: IpAddr,
    public_host: Option<String>,
    /// The origin of the public base URL declared for the listener, in its
    /// serialized form: what a browser sends as the `Origin` of the
    /// gateway's own Console page when a front serves it under that URL.
    public_origin: Option<String>,
}

impl ServedHosts {
    /// The hosts a listener bound to `listen` serves, with the host of the
    /// public base URL declared for it.
    pub(crate) fn new(listen: SocketAddr, public_base_url: Option<&str>) -> Self {
        let public = public_base_url.and_then(|url| reqwest::Url::parse(url).ok());
        Self {
            listen: listen.ip(),
            public_host: public
                .as_ref()
                .and_then(|url| url.host_str().map(normalized_host_name)),
            public_origin: public
                .filter(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
                .map(|url| url.origin().ascii_serialization()),
        }
    }

    /// The origin of the public base URL declared for the listener, as a
    /// browser names it in a request's `Origin`; none when the launch
    /// declares no public base URL.
    pub(crate) fn public_origin(&self) -> Option<&str> {
        self.public_origin.as_deref()
    }

    /// Whether a request whose `Host` header is `host` is addressed to this
    /// listener: a loopback name, the bound address (unless it binds every
    /// interface), or the public base URL's host. Ports do not matter: a
    /// page that rebinds its own name to this listener still sends that
    /// name.
    pub(crate) fn allows(&self, host: &str) -> bool {
        let name = host_name(host);
        if name == "localhost" {
            return true;
        }
        if let Ok(ip) = name.parse::<IpAddr>()
            && (ip.is_loopback() || (!self.listen.is_unspecified() && ip == self.listen))
        {
            return true;
        }
        self.public_host.as_deref() == Some(name.as_str())
    }
}

/// The host name of a `Host` header value, without its port.
fn host_name(authority: &str) -> String {
    let authority = authority.trim();
    let name = match authority.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or_default(),
        None => match authority.rsplit_once(':') {
            Some((name, port)) if port.bytes().all(|byte| byte.is_ascii_digit()) => name,
            _ => authority,
        },
    };
    normalized_host_name(name)
}

/// A host name as the Host check compares it: lowercased, without the
/// brackets of an IPv6 literal or a trailing dot.
fn normalized_host_name(name: &str) -> String {
    name.trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

// A small SSE frame arriving while the previous write awaits an ACK can
// otherwise sit in the send buffer until the client's delayed ACK timer fires.
pub(crate) fn streaming_listener(
    listener: tokio::net::TcpListener,
) -> impl axum::serve::Listener<Io = tokio::net::TcpStream, Addr = SocketAddr> {
    use axum::serve::ListenerExt;

    listener.tap_io(|socket| {
        if let Err(error) = socket.set_nodelay(true) {
            tracing::debug!(%error, "Could not enable TCP_NODELAY on HTTP connection");
        }
    })
}

/// A bound gateway HTTP listener plus the two base URLs it can be reached at:
/// the same-host form ([`http_base_url`](Self::http_base_url)) and, when the
/// launch declared one, the proxy-facing form
/// ([`advertised_base_url`](Self::advertised_base_url)).
pub struct GatewayHttpBinding {
    listener: tokio::net::TcpListener,
    local_addr: SocketAddr,
    advertised_base_url: Option<String>,
}

impl GatewayHttpBinding {
    /// Bind loopback on an ephemeral port: the default posture, and the only
    /// one both binaries had until the `http_listen` door was added.
    pub async fn bind_loopback() -> std::io::Result<Self> {
        Self::bind(DEFAULT_GATEWAY_HTTP_LISTEN).await
    }

    /// Bind an explicit address.
    ///
    /// This constructor performs NO exposure check. Callers run
    /// [`validate_http_bind_policy`] on `listen` first; both binaries do so
    /// before any bootstrap work, so a refused address costs no runtime
    /// build. Unspecified addresses (`0.0.0.0`, `::`) bind every interface;
    /// [`http_base_url`](Self::http_base_url) still reports the loopback form
    /// a same-host client dials.
    pub async fn bind(listen: SocketAddr) -> std::io::Result<Self> {
        let listener = tokio::net::TcpListener::bind(listen).await?;
        let local_addr = listener.local_addr()?;
        Ok(Self {
            listener,
            local_addr,
            advertised_base_url: None,
        })
    }

    /// Record the base URL clients on the far side of a proxy use to reach
    /// this listener (`https://mob.example.com`, `http://192.168.0.10:8080`).
    /// It is carried into the init result as `http_public_base_url` and is
    /// never used to bind. A trailing `/` is dropped so route concatenation
    /// stays uniform with [`http_base_url`](Self::http_base_url).
    pub fn with_advertised_base_url(mut self, base_url: Option<String>) -> Self {
        self.advertised_base_url = base_url.map(|url| url.trim_end_matches('/').to_string());
        self
    }

    /// The kernel-assigned port (meaningful for `HOST:0` binds).
    pub fn port(&self) -> u16 {
        self.local_addr.port()
    }

    /// The address the listener is actually bound to, as the kernel reports
    /// it (`0.0.0.0:8080` stays `0.0.0.0:8080`).
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// The address a client ON THIS HOST dials: the bound address with an
    /// unspecified IP mapped to the loopback of the same family.
    pub fn reachable_addr(&self) -> SocketAddr {
        loopback_reachable_addr(self.local_addr)
    }

    /// `http://<reachable_addr>`: what the init result reports as
    /// `http_base_url`. For the default loopback bind this is byte-identical
    /// to every earlier release (`http://127.0.0.1:<port>`); for `0.0.0.0` it
    /// is still a URL that resolves on this host, because the SDK that
    /// spawned the gateway shares its network namespace and dials this form
    /// for SSE, multipart and console RPC.
    pub fn http_base_url(&self) -> String {
        format!("http://{}", self.reachable_addr())
    }

    /// The proxy-facing base URL declared at launch, if any.
    pub fn advertised_base_url(&self) -> Option<&str> {
        self.advertised_base_url.as_deref()
    }

    pub fn serve(self, app: Router) -> GatewayHttpServer {
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::watch::channel(false);
        // The server's event streams end when its HTTP drain begins, so the
        // bounded drain can join them. They stay open while the server only
        // stops accepting connections, an in-flight drain included.
        let (streams_end_tx, streams_end_rx) = tokio::sync::watch::channel(false);
        // Every route this listener serves sits behind the walk for a key
        // the JSON layer reserves for itself and for nesting deeper than a
        // value is kept: it is applied here, where the routes become one
        // served application, so no group of routes can be served without
        // it.
        let app = crate::reserved_json_keys::refusing_reserved_json_keys(app);
        let app = app.layer(axum::Extension(crate::http_sse::StreamShutdown::new(
            streams_end_rx,
        )));
        let app = app.layer(axum::Extension(ServedHosts::new(
            self.local_addr,
            self.advertised_base_url.as_deref(),
        )));
        let task = tokio::spawn(async move {
            axum::serve(streaming_listener(self.listener), app)
                .with_graceful_shutdown(async move {
                    let _ = shutdown_rx.changed().await;
                })
                .await
        });
        GatewayHttpServer {
            shutdown_tx,
            streams_end_tx,
            task: Some(task),
        }
    }
}

/// Map an unspecified bind address (`0.0.0.0`, `::`) to the loopback address
/// of the same family, keeping the port. Every other address is already the
/// one a same-host client dials: a listener bound to one interface does not
/// accept on loopback, so rewriting `192.168.0.10:8080` to `127.0.0.1:8080`
/// would advertise a URL nothing answers.
pub fn loopback_reachable_addr(bound: SocketAddr) -> SocketAddr {
    match bound.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => {
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), bound.port())
        }
        IpAddr::V6(ip) if ip.is_unspecified() => {
            SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), bound.port())
        }
        _ => bound,
    }
}

// ---------------------------------------------------------------------------
// HTTP listener exposure policy
// ---------------------------------------------------------------------------

/// Exposure policy for a gateway HTTP listener.
///
/// Mirrors `meerkat_rpc::secure_rpc::TcpBindPolicy`, the gate behind
/// `--allow-remote` on `rkat-rpc --tcp` and `rkat mob host --listen-tcp`, so
/// a Meta operator meets the same word with the same meaning: `allow_remote`
/// is an explicit transport-exposure acknowledgement, not an auth mechanism.
/// Meta does not depend on meerkat-rpc and the meerkat facade does not
/// re-export the type, so the rule lives here rather than behind a new
/// dependency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpBindPolicy {
    pub allow_remote: bool,
}

impl HttpBindPolicy {
    pub const fn local_only() -> Self {
        Self {
            allow_remote: false,
        }
    }

    pub const fn allow_remote() -> Self {
        Self { allow_remote: true }
    }

    /// The policy both gateways resolve at init: a non-loopback bind is
    /// permitted when the launch acknowledged it (`allow_remote`) OR when the
    /// console enforces app auth on every request, because then the listener
    /// carries its own access boundary. `meta_gateway` builds its decision
    /// state with `require_app_auth: false` and has no auth ingress, so on
    /// that binary only the acknowledgement can open the gate.
    pub fn for_gateway(allow_remote: bool, decisions: &RuntimeDecisionState) -> Self {
        Self {
            allow_remote: allow_remote || ConsoleAuthPosture::of(decisions).is_enforced(),
        }
    }
}

/// Which gateway binary is speaking, for refusals and log lines that name
/// their surface. The set is closed (the two bundled binaries) and `Display`
/// is the binary name, so a call site cannot misspell the surface into an
/// operator-facing message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewaySurface {
    /// The SDK stdin JSON-RPC gateway.
    RpcGateway,
    /// The standalone console/HTTP gateway.
    MetaGateway,
}

impl GatewaySurface {
    /// The binary name as it appears in messages and log lines.
    pub const fn name(self) -> &'static str {
        match self {
            Self::RpcGateway => "rpc_gateway",
            Self::MetaGateway => "meta_gateway",
        }
    }
}

impl std::fmt::Display for GatewaySurface {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// How the console on a gateway listener treats its callers, classified once
/// from the decision state the console will serve with.
///
/// One three-state fact with one classifier, consumed by the bind gate
/// ([`HttpBindPolicy::for_gateway`] opens on `Enforced` alone), by
/// [`warn_on_non_loopback_bind`] (which names the posture) and by
/// `rpc_gateway`'s startup warning (which fires on `ClosedToEveryCaller`).
/// A `require_app_auth` console with an empty JWKS protects the listener by
/// refusing everyone, which is not the same as authenticating it, and is
/// deliberately not enough to open the bind gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleAuthPosture {
    /// `require_app_auth` is false: every request is admitted.
    Open,
    /// `require_app_auth` is true but the trusted JWKS carries no key, so no
    /// bearer token can verify and every request is refused with 401. This is
    /// what an SDK launch gets with neither `runtime_options.auth_config` nor
    /// `console_require_app_auth = false`.
    ClosedToEveryCaller,
    /// `require_app_auth` is true and the trusted JWKS carries at least one
    /// key: the console authenticates its callers on its own.
    Enforced,
}

impl ConsoleAuthPosture {
    /// Classify `decisions`. The trusted JWKS is parsed here and nowhere else.
    pub fn of(decisions: &RuntimeDecisionState) -> Self {
        if !decisions.console.require_app_auth {
            return Self::Open;
        }
        if crate::parse_jwks_json(&decisions.trusted_oidc.jwks_json).is_ok() {
            Self::Enforced
        } else {
            Self::ClosedToEveryCaller
        }
    }

    /// Whether the console authenticates its callers on its own: the only
    /// posture that opens the bind gate without `allow_remote`.
    pub const fn is_enforced(self) -> bool {
        matches!(self, Self::Enforced)
    }
}

/// Why a requested HTTP listen address was refused before the listener opened.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HttpBindPolicyError {
    /// The address is not loopback and neither the acknowledgement nor
    /// enforced console auth permits the exposure.
    RemoteBindRequiresExplicitAllow {
        surface: GatewaySurface,
        listen: SocketAddr,
    },
}

impl std::fmt::Display for HttpBindPolicyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RemoteBindRequiresExplicitAllow { surface, listen } => write!(
                f,
                "{surface} HTTP listen address `{listen}` is not loopback. Meta binds 127.0.0.1 \
                 unless the console enforces app auth (auth_config with a trusted signing key) or \
                 the launch acknowledges the exposure with allow_remote \
                 (runtime_options.allow_remote = true on rpc_gateway; the allow_remote init param, \
                 --allow-remote, or META_HTTP_ALLOW_REMOTE=1 on meta_gateway). allow_remote is \
                 an exposure acknowledgement, not an auth mechanism: without app auth the \
                 console treats every caller as one anonymous caller, even behind a proxy that \
                 signs people in. To tell people apart, configure auth_config so the console \
                 verifies each person's token"
            ),
        }
    }
}

impl std::error::Error for HttpBindPolicyError {}

/// Enforce a loopback-only HTTP listener unless `policy` permits remote.
///
/// Pure and synchronous so both binaries can run it before bootstrap and a
/// refusal costs nothing but the init reply.
pub fn validate_http_bind_policy(
    surface: GatewaySurface,
    listen: SocketAddr,
    policy: HttpBindPolicy,
) -> Result<(), HttpBindPolicyError> {
    if policy.allow_remote || listen.ip().is_loopback() {
        return Ok(());
    }
    Err(HttpBindPolicyError::RemoteBindRequiresExplicitAllow { surface, listen })
}

/// The loud warning every non-loopback bind logs, whatever opened the gate.
/// Mirrors `meta_flow_editor`'s `--listen` warning: an operator must not be
/// able to expose the console, JSON-RPC, blob, SSE and live routes to a
/// network without a line in the log saying so. Emitted at WARN so it passes
/// the default `warn,meerkat_meta=info` filter on both binaries.
pub fn warn_on_non_loopback_bind(
    surface: GatewaySurface,
    bound: SocketAddr,
    decisions: &RuntimeDecisionState,
) {
    if bound.ip().is_loopback() {
        return;
    }
    let console_auth = match ConsoleAuthPosture::of(decisions) {
        ConsoleAuthPosture::Enforced => "console app auth is enforced",
        ConsoleAuthPosture::ClosedToEveryCaller => {
            "the console requires app auth but trusts no key (refuses every caller)"
        }
        ConsoleAuthPosture::Open => {
            "the console is OPEN (no app auth): every caller is one anonymous caller, even \
             behind a proxy that signs people in"
        }
    };
    tracing::warn!(
        %bound,
        "{surface} HTTP listener is bound to a NON-LOOPBACK address; {console_auth}; every route \
         on this listener (console, JSON-RPC, blobs, SSE, live) is reachable by anyone who can \
         reach {bound}. Bind 127.0.0.1 (the default) unless people must reach it from other \
         hosts, and configure auth_config to tell them apart"
    );
}

/// Why an `http_listen` or `http_public_base_url` declaration was refused
/// before anything was bound. Every caller formats it into an init reply or a
/// launch error with `Display`; the variants exist so the shape is matchable
/// and the texts have one owner.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum HttpExposureParseError {
    /// The listen value is not `HOST:PORT` with an IP literal.
    ListenAddress {
        value: String,
        source: std::net::AddrParseError,
    },
    /// `--http-listen` was the last argument.
    ListenFlagMissingValue,
    /// `--http-listen` carried a value that is not `HOST:PORT`.
    ListenFlagAddress {
        value: String,
        source: std::net::AddrParseError,
    },
    /// The advertised base is not an absolute `http://` or `https://` URL.
    PublicBaseUrlNotAbsoluteHttp { value: String },
    /// The advertised base is a bare scheme with no host.
    PublicBaseUrlNoHost { value: String },
}

impl std::fmt::Display for HttpExposureParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn listen_address(
            f: &mut std::fmt::Formatter<'_>,
            value: &str,
            source: &std::net::AddrParseError,
        ) -> std::fmt::Result {
            write!(
                f,
                "`{value}` is not a HOST:PORT socket address ({source}); use an IP literal such \
                 as 127.0.0.1:0 or 0.0.0.0:8080"
            )
        }
        match self {
            Self::ListenAddress { value, source } => listen_address(f, value, source),
            Self::ListenFlagMissingValue => f.write_str(
                "--http-listen requires an address (HOST:PORT, e.g. 127.0.0.1:8080 or 0.0.0.0:8080)",
            ),
            Self::ListenFlagAddress { value, source } => {
                f.write_str("--http-listen: ")?;
                listen_address(f, value, source)
            }
            Self::PublicBaseUrlNotAbsoluteHttp { value } => write!(
                f,
                "`{value}` must be an absolute http:// or https:// URL, e.g. https://mob.example.com"
            ),
            Self::PublicBaseUrlNoHost { value } => write!(f, "`{value}` names no host"),
        }
    }
}

impl std::error::Error for HttpExposureParseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::ListenAddress { source, .. } | Self::ListenFlagAddress { source, .. } => {
                Some(source)
            }
            Self::ListenFlagMissingValue
            | Self::PublicBaseUrlNotAbsoluteHttp { .. }
            | Self::PublicBaseUrlNoHost { .. } => None,
        }
    }
}

/// Parse a `HOST:PORT` HTTP listen address. IP literals only (`127.0.0.1:0`,
/// `0.0.0.0:8080`, `[::]:8080`), the same rule as `meta_flow_editor
/// --listen`; no DNS resolution, so a hostname is a typed refusal here rather
/// than a bind that resolves differently on the next host.
pub fn parse_http_listen_addr(value: &str) -> Result<SocketAddr, HttpExposureParseError> {
    value
        .trim()
        .parse::<SocketAddr>()
        .map_err(|source| HttpExposureParseError::ListenAddress {
            value: value.to_string(),
            source,
        })
}

/// Parse the proxy-facing base URL a launch advertises. It must be an absolute
/// `http://` or `https://` URL; a trailing `/` is dropped so `{base}/console`
/// concatenation matches the local `http_base_url`.
pub fn parse_http_public_base_url(value: &str) -> Result<String, HttpExposureParseError> {
    let trimmed = value.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err(HttpExposureParseError::PublicBaseUrlNotAbsoluteHttp {
            value: value.to_string(),
        });
    }
    let base = trimmed.trim_end_matches('/');
    if base == "http:" || base == "https:" {
        return Err(HttpExposureParseError::PublicBaseUrlNoHost {
            value: value.to_string(),
        });
    }
    Ok(base.to_string())
}

/// Extract and validate the optional `--http-listen HOST:PORT` flag, the
/// sibling of [`parse_control_listen_arg`] for the HTTP listener. Same
/// argv convention: `args` is argv without the program name.
pub fn parse_http_listen_arg(
    args: &[String],
) -> Result<Option<SocketAddr>, HttpExposureParseError> {
    let Some(position) = args.iter().position(|arg| arg == "--http-listen") else {
        return Ok(None);
    };
    let Some(value) = args.get(position + 1) else {
        return Err(HttpExposureParseError::ListenFlagMissingValue);
    };
    value
        .trim()
        .parse::<SocketAddr>()
        .map(Some)
        .map_err(|source| HttpExposureParseError::ListenFlagAddress {
            value: value.clone(),
            source,
        })
}

pub struct GatewayHttpServer {
    shutdown_tx: tokio::sync::watch::Sender<bool>,
    /// Flipped as the HTTP drain begins ([`Self::shutdown`]): the event
    /// streams the server serves end on it.
    streams_end_tx: tokio::sync::watch::Sender<bool>,
    task: Option<tokio::task::JoinHandle<std::io::Result<()>>>,
}

#[derive(Debug)]
pub enum GatewayHttpDrainOutcome {
    Completed(std::io::Result<()>),
    TimedOut,
    JoinFailed(String),
}

impl GatewayHttpServer {
    /// Stop accepting connections. Requests and streams already open
    /// continue until [`Self::shutdown`] joins them within its drain bound.
    /// Idempotent.
    pub fn stop_accepting(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    /// Stop admission and join the actual HTTP task. This is shared by normal
    /// active shutdown and failures during later gateway composition.
    pub async fn shutdown(mut self) -> GatewayHttpDrainOutcome {
        self.stop_accepting();
        // The drain begins: the open event streams end, so it can join them.
        self.streams_end_tx.send_replace(true);
        if let Some(mut task) = self.task.take() {
            match tokio::time::timeout(GATEWAY_HTTP_DRAIN_TIMEOUT, &mut task).await {
                Ok(Ok(result)) => GatewayHttpDrainOutcome::Completed(result),
                Ok(Err(error)) => GatewayHttpDrainOutcome::JoinFailed(error.to_string()),
                Err(_) => {
                    task.abort();
                    let _ = task.await;
                    GatewayHttpDrainOutcome::TimedOut
                }
            }
        } else {
            GatewayHttpDrainOutcome::Completed(Ok(()))
        }
    }

    /// Wait for an unexpected server exit. Cancellation-safe: when used in a
    /// `select!` and another branch wins, the owned task remains available to
    /// the ordered shutdown path.
    pub async fn wait(&mut self) -> GatewayHttpDrainOutcome {
        let Some(task) = self.task.as_mut() else {
            return GatewayHttpDrainOutcome::Completed(Ok(()));
        };
        let outcome = match task.await {
            Ok(result) => GatewayHttpDrainOutcome::Completed(result),
            Err(error) => GatewayHttpDrainOutcome::JoinFailed(error.to_string()),
        };
        self.task = None;
        outcome
    }
}

pub struct GatewayShutdownOutcome<Cleanup> {
    pub http: GatewayHttpDrainOutcome,
    pub runtime: GatewayRuntimeShutdown,
    pub cleanup: Cleanup,
}

/// What a gateway saw of its runtime's shutdown.
#[derive(Debug)]
pub struct GatewayRuntimeShutdown {
    /// The runtime's own report; `None` when the horizon cut the observation
    /// off (or the task failed): cleanup is then NOT attested.
    pub report: Option<UnifiedRuntimeShutdownReport>,
    /// The member MCP settlement at the gateway's executor-exit boundary. It
    /// runs after the observation ends, whatever ended it, so every member MCP
    /// close the runtime admitted finishes its native attempt before the
    /// gateway answers and its executor is destroyed.
    pub member_mcp_at_exit: crate::MemberMcpSettlement,
}

/// What a gateway may say of its runtime's shutdown in its closing log line.
/// It says "complete" only on a report that attests the runtime's cleanup.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum GatewayRuntimeClosing {
    /// The runtime reported, and its cleanup completed.
    CleanupCompleted,
    /// The runtime reported, every other phase reached its boundary, and its
    /// durable child mobs are held until this process exits
    /// ([`UnifiedRuntimeShutdownReport::cleanup_retained_until_process_exit`]).
    /// Cleanup is not complete; ending the process is what releases them.
    CleanupRetainedUntilProcessExit,
    /// The runtime reported, and its cleanup did not complete: the phases
    /// that did not reach their boundary, each as one fixed word.
    CleanupNotCompleted {
        /// `event_drain`, `mob_stop`, `identity_authority_release`,
        /// `delivery_settlement`, `module_shutdown`, `retired_supervisor_cleanup`,
        /// `member_mcp_settlement` or `child_mob_stand_down`.
        not_completed: Vec<&'static str>,
    },
    /// There is no report: the gateway's horizon cut the observation off, or
    /// the shutdown task failed. Nothing is attested.
    ReportAbsent,
}

impl GatewayRuntimeShutdown {
    /// What the gateway's closing line may say of the runtime's shutdown, by
    /// the report the gateway observed.
    pub fn closing(&self) -> GatewayRuntimeClosing {
        let Some(report) = &self.report else {
            return GatewayRuntimeClosing::ReportAbsent;
        };
        if report.cleanup_completed() {
            GatewayRuntimeClosing::CleanupCompleted
        } else if report.cleanup_retained_until_process_exit() {
            GatewayRuntimeClosing::CleanupRetainedUntilProcessExit
        } else {
            GatewayRuntimeClosing::CleanupNotCompleted {
                not_completed: report.phases_not_completed(),
            }
        }
    }
}

async fn ordered_shutdown_tail<
    BeforeRuntime,
    BeforeFuture,
    RuntimeFuture,
    RuntimeOutput,
    Cleanup,
    CleanupFuture,
    CleanupOutput,
>(
    before_runtime: BeforeRuntime,
    runtime_shutdown: RuntimeFuture,
    cleanup: Cleanup,
) -> (RuntimeOutput, CleanupOutput)
where
    BeforeRuntime: FnOnce() -> BeforeFuture,
    BeforeFuture: std::future::Future<Output = ()>,
    RuntimeFuture: std::future::Future<Output = RuntimeOutput>,
    Cleanup: FnOnce() -> CleanupFuture,
    CleanupFuture: std::future::Future<Output = CleanupOutput>,
{
    before_runtime().await;
    let runtime = runtime_shutdown.await;
    let cleanup = cleanup().await;
    (runtime, cleanup)
}

impl GatewayComposition<ActiveGateway> {
    /// One authoritative shutdown order for both gateway profiles:
    ///
    /// 1. stop HTTP admission and bound its outer-handler drain;
    /// 2. run the profile's pre-runtime hook, then stop and join the shared
    ///    event-drain task;
    /// 3. cooperatively await the runtime's authority cleanup within the
    ///    established SDK horizon;
    /// 4. only then run profile cleanup (for example registry removal).
    pub async fn shutdown<BeforeRuntime, BeforeFuture, Cleanup, CleanupFuture, CleanupOutput>(
        &self,
        server: GatewayHttpServer,
        before_runtime: BeforeRuntime,
        cleanup: Cleanup,
    ) -> GatewayShutdownOutcome<CleanupOutput>
    where
        BeforeRuntime: FnOnce() -> BeforeFuture,
        BeforeFuture: std::future::Future<Output = ()>,
        Cleanup: FnOnce() -> CleanupFuture,
        CleanupFuture: std::future::Future<Output = CleanupOutput>,
    {
        let http = server.shutdown().await;

        let runtime_shutdown = shutdown_gateway_runtime(Arc::clone(&self.state.runtime));
        let (runtime, cleanup) = ordered_shutdown_tail(
            || async {
                before_runtime().await;
                self.state.stop_event_drain().await;
            },
            runtime_shutdown,
            cleanup,
        )
        .await;
        GatewayShutdownOutcome {
            http,
            runtime,
            cleanup,
        }
    }
}

/// Observe the runtime's authority cleanup within the established SDK horizon,
/// then hold the gateway's executor-exit boundary for its member MCP closes.
///
/// The entered `UnifiedRuntime::shutdown` runs in its own task, which owns a
/// runtime reference, so the horizon bounds only this observation: at the
/// horizon the shutdown is not cancelled here, and it keeps running with its
/// cleanup owners (module processes included) until it completes or the
/// process exits. A gateway process exits after its shutdown answer, so a
/// report of `None`, meaning the horizon elapsed (or the task failed), attests
/// nothing. The horizon never discards a member MCP close still in its native
/// attempt: the member MCP settlement runs again here, after the observation
/// and before the gateway answers, and waits for every close's native
/// outcome, past a deadline Meerkat broke if it must, so the executor this
/// returns to owns no pending member MCP close. As long as Meerkat keeps its
/// own close bound, that takes at most
/// [`MEMBER_MCP_SETTLEMENT_BUDGET`](crate::MEMBER_MCP_SETTLEMENT_BUDGET).
pub(crate) async fn shutdown_gateway_runtime(
    runtime: Arc<UnifiedRuntime>,
) -> GatewayRuntimeShutdown {
    shutdown_gateway_runtime_within(runtime, GATEWAY_RUNTIME_SHUTDOWN_TIMEOUT).await
}

async fn shutdown_gateway_runtime_within(
    runtime: Arc<UnifiedRuntime>,
    horizon: Duration,
) -> GatewayRuntimeShutdown {
    let shutdown = tokio::spawn({
        let runtime = Arc::clone(&runtime);
        async move { runtime.shutdown().await }
    });
    let report = observe_runtime_shutdown(shutdown, horizon).await;
    let member_mcp_at_exit = runtime.settle_member_mcp_to_exit().await;
    GatewayRuntimeShutdown {
        report,
        member_mcp_at_exit,
    }
}

async fn observe_runtime_shutdown(
    shutdown: tokio::task::JoinHandle<UnifiedRuntimeShutdownReport>,
    horizon: Duration,
) -> Option<UnifiedRuntimeShutdownReport> {
    match tokio::time::timeout(horizon, shutdown).await {
        Ok(Err(error)) => {
            tracing::warn!(%error, "gateway runtime shutdown task failed; cleanup not attested");
            None
        }
        Ok(Ok(report)) => {
            if !report.cleanup_completed() {
                tracing::warn!(
                    drain_timed_out = report.drain.timed_out,
                    mob_stop = ?report.mob_stop,
                    // What became of the mob's terminal teardown: a skipped
                    // one is otherwise visible only in the report.
                    mob_terminal_shutdown = %report.mob_terminal_shutdown.diagnostic_label(),
                    identity_authority_release = ?report.identity_authority_release,
                    orphan_processes = report.module_shutdown.orphan_processes,
                    delivery_settlement = ?report.module_shutdown.delivery_settlement,
                    "gateway runtime shutdown completed without cleanup attestation"
                );
            }
            Some(report)
        }
        Err(_) => {
            tracing::warn!(
                timeout_ms = horizon.as_millis(),
                "gateway runtime shutdown exceeded its bounded horizon; the entered shutdown \
                 keeps running only until the process exits, and cleanup is not attested"
            );
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Boot preamble
// ---------------------------------------------------------------------------

/// Worker stack size for gateway tokio runtimes.
///
/// Meerkat's generated machine-authority apply path needs deep worker stacks;
/// this mirrors meerkat-rpc's explicit 16 MiB tokio worker sizing. Both
/// gateway binaries had this constant inline and identical.
const GATEWAY_WORKER_STACK_BYTES: usize = 16 * 1024 * 1024;

/// Build the multi-threaded tokio runtime both gateway binaries run on.
///
/// Its worker count is meerkat's `RKAT_WORKER_THREADS`, then Tokio's
/// `TOKIO_WORKER_THREADS`, as
/// [`meerkat_runtime::host_stack::worker_threads_from_env`] validates them;
/// with neither set, Tokio starts one worker per available CPU. A value that
/// is not a whole number of at least 1 is refused as an `InvalidInput` error
/// naming the variable, before any worker starts.
///
/// The runtime carries meerkat's idle memory return when
/// `RKAT_IDLE_MEMORY_RETURN_SECS` sets a number of seconds
/// ([`meerkat_runtime::host_stack::idle_memory_return_from_env`]): a task of
/// this runtime that hands the memory the C library holds free back to the
/// system once the gateway's sessions are idle. Unset or 0 starts nothing,
/// and a value that is not a whole number of seconds is refused like a bad
/// worker count.
///
/// The error is returned rather than handled: the two binaries report a
/// build failure differently on purpose - `meta_gateway` emits a JSON-RPC
/// init error on stdout (its parent is an SDK reading the handshake),
/// `rpc_gateway` writes to stderr. Only the builder itself is shared.
pub fn gateway_tokio_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    let worker_threads = meerkat_runtime::host_stack::worker_threads_from_env()
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
    let idle_memory_return = meerkat_runtime::host_stack::idle_memory_return_from_env()
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidInput, error))?;
    let runtime = gateway_tokio_runtime_with(worker_threads)?;
    if let Some(idle_memory_return) = idle_memory_return {
        // Detached: the task ends with the runtime.
        drop(meerkat_runtime::idle_memory_return::spawn(
            runtime.handle(),
            idle_memory_return,
        ));
    }
    Ok(runtime)
}

/// [`gateway_tokio_runtime`] with its worker count already resolved; `None`
/// keeps Tokio's one worker per available CPU.
///
/// The runtime's threads carry meerkat's thread mark
/// ([`meerkat_runtime::host_stack::mark_runtime_thread`]): a gateway task
/// that waits for an operations registry's durable write hands its worker
/// back for the wait, so waits made by members and mobs do not use up the
/// gateway's workers.
fn gateway_tokio_runtime_with(
    worker_threads: Option<std::num::NonZeroUsize>,
) -> std::io::Result<tokio::runtime::Runtime> {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder
        .enable_all()
        .thread_stack_size(GATEWAY_WORKER_STACK_BYTES)
        .on_thread_start(meerkat_runtime::host_stack::mark_runtime_thread);
    if let Some(workers) = worker_threads {
        builder.worker_threads(workers.get());
    }
    builder.build()
}

/// Default tracing filter for a gateway binary when `RUST_LOG` is unset:
/// this crate's own targets at INFO, the binary's own target at INFO,
/// dependencies at WARN, and the idle memory return's own target at INFO.
///
/// The idle memory return is the one dependency target let through: its
/// lines are written only by a gateway whose operator turned it on
/// (`RKAT_IDLE_MEMORY_RETURN_SECS`), and they are the operator's only word
/// that it is on and what it returned.
///
/// The binary target is a parameter and NOT a shared constant. Collapsing
/// the two filters into one string would silence whichever binary lost its
/// target, and the operationally significant boot phases (the one-time
/// head-canonical conversion, continuity repair, storage-verb migration
/// progress) report at INFO. A 2026-07 production deploy was aborted because
/// a supervisor read a silent-but-working migration as a hang.
pub fn default_tracing_filter(binary_target: &str) -> String {
    format!("warn,meerkat_meta=info,{binary_target}=info,meerkat_runtime::idle_memory_return=info")
}

/// Install the gateway tracing subscriber on stderr, then the panic hook.
///
/// Stderr, never stdout: stdout carries the init JSON handshake and the
/// storage verbs' report output. `RUST_LOG` overrides the default filter.
///
/// The panic hook goes in here rather than in each binary's `main` so the
/// two gateways cannot drift on it, and so a panic is reported through the
/// same subscriber, with the same timestamps and filter, as the run-loop exit
/// line the binaries log. See [`install_gateway_panic_hook`].
pub fn init_gateway_tracing(binary_target: &str) {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new(default_tracing_filter(binary_target))
            }),
        )
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();
    install_gateway_panic_hook();
}

/// Report every panic through `tracing::error!` before the previously
/// installed hook (normally the default one) prints its own message.
///
/// A panic on a tokio worker unwinds one task; the runtime and the process
/// keep going, and the only trace is the default hook's plain-text line on
/// stderr: no timestamp, no target, and gone if stderr was redirected away
/// from the log stream. The panic in that case surfaces days later as "a
/// member stopped answering" with nothing to grep for. Routing it through
/// tracing puts the thread, source location and payload in the log stream
/// itself, at ERROR so no sane filter drops it, next to the line that names
/// which `select!` branch ended the gateway. Together they let an operator
/// tell a crash-shaped exit from a supervisor's SIGTERM from a stdin EOF,
/// which one report of "the gateway process exited, all endpoints 000" could
/// not.
///
/// The previous hook still runs afterwards, so `RUST_BACKTRACE` keeps
/// working and a host that installed its own hook before calling
/// [`init_gateway_tracing`] keeps it. Re-entrancy is safe: tracing drops an
/// event emitted from inside a subscriber callback rather than recursing, so
/// a panic raised while formatting a log line does not abort the process
/// from inside this hook.
pub fn install_gateway_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log_panic(info);
        previous(info);
    }));
}

/// The tracing half of the panic hook, separate so the log shape is one
/// place. Fields: `thread`, `file`, `line`, `column`, `payload`.
fn log_panic(info: &std::panic::PanicHookInfo<'_>) {
    let payload = panic_payload_text(info.payload());
    let current = std::thread::current();
    let thread = current.name().unwrap_or("<unnamed>");
    match info.location() {
        Some(location) => tracing::error!(
            thread,
            file = location.file(),
            line = location.line(),
            column = location.column(),
            payload,
            "panic"
        ),
        None => tracing::error!(thread, payload, "panic (location unavailable)"),
    }
}

/// `panic!("literal")` carries a `&str`, `panic!("{x}")` carries a `String`;
/// anything else (`panic_any`) has no text to show.
fn panic_payload_text(payload: &(dyn std::any::Any + Send)) -> &str {
    if let Some(text) = payload.downcast_ref::<&str>() {
        text
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.as_str()
    } else {
        "<non-string panic payload>"
    }
}

/// Extract and validate the optional `--control-listen <addr>` flag.
///
/// `args` is argv WITHOUT the program name at both call sites, arrived at
/// two different ways: `meta_gateway` collects `std::env::args().skip(1)`,
/// `rpc_gateway` collects the whole argv and passes `&args[1..]`. The scan is
/// by exact flag match, so the distinction would not matter anyway, but it is
/// stated because it did not hold when this doc was first written.
pub fn parse_control_listen_arg(args: &[String]) -> Result<Option<ControlListenAddr>, String> {
    let Some(position) = args.iter().position(|arg| arg == "--control-listen") else {
        return Ok(None);
    };
    let Some(value) = args.get(position + 1) else {
        return Err(
            "--control-listen requires an address (tcp://host:port or uds:///path)".to_string(),
        );
    };
    ControlListenAddr::parse(value)
        .map(Some)
        .map_err(|error| format!("--control-listen: {error}"))
}

/// `--write-mcp-apps-sandbox <dir>`: write the MCP Apps sandbox proxy this
/// binary embeds ([`crate::mcp_apps_sandbox`]) into `<dir>` and print each
/// written file as `<sha256>  <path>` on stdout. `None` when the flag is
/// absent; otherwise the process exit code: `0` after writing, `1` when a
/// file could not be written, `2` when the directory is missing. Both
/// gateways handle it before anything else, so it reads no init request and
/// starts no runtime. Same argv convention as [`parse_control_listen_arg`].
pub fn write_mcp_apps_sandbox_arg(args: &[String]) -> Option<i32> {
    use sha2::Digest as _;
    let position = args
        .iter()
        .position(|arg| arg == "--write-mcp-apps-sandbox")?;
    let Some(dir) = args
        .get(position + 1)
        .filter(|value| !value.starts_with("--"))
    else {
        eprintln!("--write-mcp-apps-sandbox requires a directory");
        return Some(2);
    };
    let written = match crate::mcp_apps_sandbox::write_mcp_apps_sandbox(Path::new(dir)) {
        Ok(written) => written,
        Err(error) => {
            eprintln!(
                "--write-mcp-apps-sandbox: cannot write the MCP Apps sandbox to {dir}: {error}"
            );
            return Some(1);
        }
    };
    for path in written {
        match std::fs::read(&path) {
            Ok(bytes) => println!("{:x}  {}", sha2::Sha256::digest(&bytes), path.display()),
            Err(error) => {
                eprintln!(
                    "--write-mcp-apps-sandbox: cannot read back {}: {error}",
                    path.display()
                );
                return Some(1);
            }
        }
    }
    Some(0)
}

// ---------------------------------------------------------------------------
// Host configuration ingress
// ---------------------------------------------------------------------------

/// A top-level `mob.toml` table that belongs to meerkat's HOST config
/// (`config.toml`), not to the mob definition.
///
/// `MobDefinition::from_toml` deserializes without `deny_unknown_fields`, so a
/// `[self_hosted]` or `[realm]` table written into `mob.toml` was dropped in
/// silence, and the first self-hosted member then died at build time with
/// "self-hosted model '..' is not registered in config", two layers away from
/// the file that caused it. Both gateways refuse the table at init instead
/// and name the option that carries the host config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum HostConfigTableInMobToml {
    /// `[self_hosted]`: serving endpoints and model aliases.
    SelfHosted,
    /// `[realm]`: backend, auth and binding profiles.
    Realm,
}

impl HostConfigTableInMobToml {
    /// Every table this check refuses, in the order it reports them.
    pub const ALL: [Self; 2] = [Self::SelfHosted, Self::Realm];

    /// The table name as written in TOML.
    pub fn table(self) -> &'static str {
        match self {
            Self::SelfHosted => "self_hosted",
            Self::Realm => "realm",
        }
    }
}

impl std::fmt::Display for HostConfigTableInMobToml {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "mob.toml declares a top-level [{table}] table, which is meerkat host configuration \
             that the mob definition parser ignores; move it into the meerkat config.toml and \
             point the gateway at that file: runtime_options.meerkat_config_path on rpc_gateway, \
             or the meerkat_config_path init param (default <workspace>/.rkat/config.toml) on \
             meta_gateway",
            table = self.table()
        )
    }
}

impl std::error::Error for HostConfigTableInMobToml {}

/// Refuse `[self_hosted]` and `[realm]` at the top level of a `mob.toml`
/// document.
///
/// Runs on the RAW text, because by the time a typed `MobDefinition` exists
/// the tables are already gone. Text that is not valid TOML is accepted here:
/// `MobDefinition::from_toml` owns that verdict and reports it with its own
/// message, and both gateways run it first.
pub fn refuse_host_config_tables_in_mob_toml(
    mob_toml: &str,
) -> Result<(), HostConfigTableInMobToml> {
    let Ok(toml::Value::Table(document)) = toml::from_str::<toml::Value>(mob_toml) else {
        return Ok(());
    };
    match HostConfigTableInMobToml::ALL
        .into_iter()
        .find(|table| document.contains_key(table.table()))
    {
        Some(table) => Err(table),
        None => Ok(()),
    }
}

/// Describe a `MobDefinition::from_toml` failure for the operator who wrote
/// the `mob.toml`, adding what Meerkat's own message cannot know about an
/// upgrade from MobKit.
///
/// Meerkat refuses a profile prompt key (`system_prompt`, `prompt`,
/// `instructions`) because no profile field carries it, and its message names
/// where the member prompt lives. MobKit 0.8.31 and earlier dropped such a key
/// without a warning, so an upgraded config that kept it now stops at init
/// although the key never did anything. The description says so: removing
/// the key keeps the behaviour the deployment had. Every other failure keeps
/// Meerkat's message unchanged.
pub fn describe_mob_definition_error(error: &meerkat_mob::MobError) -> String {
    match error {
        meerkat_mob::MobError::UnsupportedProfileKey { profile, key } => format!(
            "{error}. MobKit 0.8.31 and earlier dropped '{key}' without a warning, so the \
             key had no effect on the members of profile '{profile}', and removing the key \
             keeps that behaviour. To set their prompt, list a skill in the profile \
             (skills = [\"<id>\"] under [profiles.{profile}]) and define it as a [skills.<id>] \
             table with source = \"inline\" and content = \"...\""
        ),
        other => other.to_string(),
    }
}

/// Why a meerkat host `config.toml` could not become a gateway's agent
/// config. Both binaries refuse init on it: an operator who pointed the
/// gateway at a file expects that file in force, and booting from
/// `Config::default()` instead would resurface as an unexplained
/// "self-hosted model is not registered in config" at the first member build.
#[derive(Debug)]
#[non_exhaustive]
pub enum GatewayHostConfigError {
    /// The file could not be read.
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The file is not a valid meerkat config document.
    Parse {
        path: PathBuf,
        source: meerkat::ConfigError,
    },
    /// The file parsed but fails meerkat's own `Config::validate` against the
    /// canonical catalog: a `[self_hosted.models.<id>]` alias naming a server
    /// that is not declared, a `[models.<id>]` row colliding with a catalog
    /// id, a zero compaction threshold. These are exactly the errors `rkat`
    /// and `rkat-rpc` refuse at load and that would otherwise surface at the
    /// first member build.
    Invalid {
        path: PathBuf,
        source: meerkat::ConfigError,
    },
}

impl std::fmt::Display for GatewayHostConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read { path, source } => {
                write!(
                    f,
                    "failed to read meerkat config {}: {source}",
                    path.display()
                )
            }
            Self::Parse { path, source } => {
                write!(f, "meerkat config {} is invalid: {source}", path.display())
            }
            Self::Invalid { path, source } => {
                write!(
                    f,
                    "meerkat config {} does not validate: {source}",
                    path.display()
                )
            }
        }
    }
}

impl std::error::Error for GatewayHostConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read { source, .. } => Some(source),
            Self::Parse { source, .. } | Self::Invalid { source, .. } => Some(source),
        }
    }
}

/// What the meerkat host `config.toml` at `path` states about the WorkGraph
/// attention weighing ledger: the two `[tools]` keys
/// ([`meerkat::WorkGraphAttentionHostKeys`]), read from the file itself.
///
/// The typed configuration [`load_gateway_host_config`] returns does not
/// carry them, so a gateway that is handed a host config path reads them
/// here, from the same file and nothing else, and hands them to the place
/// its WorkGraph store is opened. A file that does not read or is not TOML,
/// and a key whose value is of another type, are refused by path.
pub fn load_gateway_host_workgraph_attention(
    path: &Path,
) -> Result<meerkat::WorkGraphAttentionHostKeys, GatewayHostConfigError> {
    let text = std::fs::read_to_string(path).map_err(|source| GatewayHostConfigError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    meerkat::WorkGraphAttentionHostKeys::from_toml_str(&text).map_err(|source| {
        GatewayHostConfigError::Parse {
            path: path.to_path_buf(),
            source,
        }
    })
}

/// Load a meerkat host `config.toml` as the base config for every agent a
/// gateway builds.
///
/// One explicit file, merged over `Config::default()` with meerkat's own
/// file-merge semantics (`Config::merge_toml_str`, the step `Config::load`
/// applies to a discovered `.rkat/config.toml`) and then validated with
/// meerkat's own `Config::validate` against the canonical model catalog, the
/// step `rkat` and `rkat-rpc` run after every load. No directory walk and no
/// home-directory fallback: the gateway is handed a path, so what it loads is
/// exactly what the operator named. This is what carries `[self_hosted]`,
/// `[realm]` and `[models]` to `FactoryAgentBuilder`; the caller layers the
/// gateway's own overlays (comms transport, compaction policy) on top.
pub fn load_gateway_host_config(path: &Path) -> Result<meerkat::Config, GatewayHostConfigError> {
    let text = std::fs::read_to_string(path).map_err(|source| GatewayHostConfigError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let mut config = meerkat::Config::default();
    let warnings = config
        .merge_toml_str_with_warnings(&text)
        .map_err(|source| GatewayHostConfigError::Parse {
            path: path.to_path_buf(),
            source,
        })?;
    // A persisted legacy shape (a pre-0.8.37 `[model_fallback]` table) loads
    // as no policy, with fallback off; say which file carries it.
    for warning in warnings {
        tracing::warn!(path = %path.display(), %warning, "gateway host config loaded with a warning");
    }
    // Validation is the gateway ingress being at least as strict as meerkat's
    // own: a dangling `[self_hosted.models.<id>] server = ".."` reference
    // passes the parse and would otherwise kill the first member build.
    config
        .validate(meerkat_models::canonical())
        .map_err(|source| GatewayHostConfigError::Invalid {
            path: path.to_path_buf(),
            source,
        })?;
    Ok(config)
}

// ---------------------------------------------------------------------------
// Provider credentials root
// ---------------------------------------------------------------------------

/// Check the provider credentials root a gateway launch names: the
/// credentials directory itself, as `<config dir>/meerkat/credentials` is
/// the process default's. It must be a non-empty absolute path; a relative
/// one would resolve against whatever directory the gateway runs in.
pub fn validate_provider_credentials_root(root: &Path) -> Result<(), String> {
    if root.as_os_str().is_empty() {
        return Err("the provider credentials root must not be empty".to_string());
    }
    if !root.is_absolute() {
        return Err(format!(
            "the provider credentials root must be an absolute path, got {}",
            root.display()
        ));
    }
    Ok(())
}

/// Open the provider credential store at a gateway launch's credentials root
/// (see [`validate_provider_credentials_root`]), creating the directory when
/// it is missing. Every agent factory of the launch holds a clone of the
/// returned store in place of the process default, so provider logins,
/// token refreshes and logouts read and write under the root only, with one
/// refresh authority. Any failure refuses the launch: a launch that names a
/// root never falls back to the process default.
pub fn open_provider_credentials_root(
    root: &Path,
) -> Result<meerkat::ProviderAuthPersistence, String> {
    validate_provider_credentials_root(root)?;
    std::fs::create_dir_all(root).map_err(|error| {
        format!(
            "cannot create the provider credentials root {}: {error}",
            root.display()
        )
    })?;
    meerkat::TokenStoreBackend::File {
        root: root.to_path_buf(),
    }
    .open_with_refresh_authority()
    .map_err(|error| {
        format!(
            "cannot open the provider credentials root {}: {error}",
            root.display()
        )
    })
}

// ---------------------------------------------------------------------------
// Declared host paths
// ---------------------------------------------------------------------------

/// Declare to the in-process file tools (`apply_patch`, `blob_save_file`,
/// `blob_load_file`, `view_image`) of every agent `factory` builds the paths
/// a composition keeps its state and configuration in, as Meerkat's own
/// hosts do
/// ([`meerkat::AgentFactory::with_protected_host_inputs`]): `state` are the
/// directories its stores live in (the state directory, the gateway home),
/// `named` the configuration files and roots its launch names or adopts. The
/// process default provider credential store is declared with them when it
/// is kept in files, and so is the directory `factory` keeps its sessions'
/// comms identities in: call this once the factory's user configuration
/// root is set.
///
/// Meerkat applies a declared path where it lies strictly inside the
/// directory an agent's file tools are rooted in, with everything under it,
/// and nowhere else: a path outside that directory is already out of the
/// tools' reach, and one that contains it is not applied. A `.rkat`
/// directory under the root is refused without a declaration. The
/// declaration holds for these tools' writes and reads alike: the two
/// writing tools write nothing in a declared path and the two reading tools
/// read nothing in it. It does not reach a shell, a hook or an MCP server.
pub fn declare_host_paths(
    factory: meerkat::AgentFactory,
    state: impl IntoIterator<Item = PathBuf>,
    named: impl IntoIterator<Item = PathBuf>,
) -> meerkat::AgentFactory {
    let mut inputs: Vec<(meerkat::HostInput, PathBuf)> = state
        .into_iter()
        .map(|root| (meerkat::HostInput::RealmState, root))
        .collect();
    inputs.extend(
        meerkat::TokenStoreBackend::default_auto()
            .ok()
            .as_ref()
            .and_then(meerkat::HostConfinement::credential_store_input),
    );
    if let meerkat_core::SessionCommsIdentityRoot::Durable(root) =
        factory.session_comms_identity_root()
    {
        inputs.push((meerkat::HostInput::CredentialStore, root));
    }
    let named: Vec<PathBuf> = named.into_iter().collect();
    factory.with_protected_host_inputs(&inputs, &named, &[])
}

/// Whether `tools_root`, the directory a composition's members' file tools
/// are rooted in, is `state`, a directory the composition keeps state in,
/// or lies inside it: the two physical paths when it does. Meerkat applies
/// a declared path only where it lies strictly inside the tools' root
/// ([`declare_host_paths`]), so a gateway starts only in a layout where
/// its declaration of `state` is applied or `state` is out of the tools'
/// reach, and refuses its start otherwise. A path that does not exist yet
/// is taken where its deepest existing ancestor really lies.
pub fn tools_root_in_state(tools_root: &Path, state: &Path) -> Option<(PathBuf, PathBuf)> {
    let real = |path: &Path| {
        crate::storage_layout::canonicalize_storage_root(path)
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let (root, state) = (real(tools_root), real(state));
    root.starts_with(&state).then_some((root, state))
}

/// The files a mob definition's skills are read from. A profile's skill
/// given by a file path is read from that file at each build of a member,
/// into the member's instructions, so a composition declares each such
/// file with its other paths ([`declare_host_paths`]). A relative path is
/// taken from the process working directory, as the build opens it. The
/// files' directories are not the composition's own and are not declared.
pub fn definition_skill_files(definition: &meerkat_mob::MobDefinition) -> Vec<PathBuf> {
    definition
        .skills
        .values()
        .filter_map(|source| match source {
            meerkat_mob::definition::SkillSource::Path { path } => Some(PathBuf::from(path)),
            meerkat_mob::definition::SkillSource::Inline { .. } => None,
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Schedule firing host
// ---------------------------------------------------------------------------

/// Whether a gateway's schedule host may take its store's firing authority.
///
/// A candidate launch (`runtime_options.mob_composition.authority =
/// "candidate"`) boots against the state its promoted, authoritative boot
/// adopts, or a copy of it. Its schedule host took the vacant executor lease
/// there and claimed or misfired the due occurrences: a claimed one fired its
/// target beside the authoritative gateway, and a misfired one was lost to
/// it. A candidate therefore runs no firing driver: it takes no executor
/// lease, plans, claims and misfires nothing, fires no host runnable, repairs
/// and creates no schedule, and its schedule tools refuse every change. Due
/// work stays pending for the authoritative boot, whose first tick applies
/// the stored policy exactly as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScheduleFiringRole {
    /// The launch speaks for the composition and drives due schedule work.
    Executor,
    /// A candidate launch: no firing driver, no executor lease, no durable
    /// schedule writes.
    QuiescedCandidate,
}

impl ScheduleFiringRole {
    /// The role a launch's declared composition authority gives it. Only a
    /// launch that speaks for the composition executes schedules.
    #[must_use]
    pub(crate) fn for_composition_authority(authority: CompositionAuthority) -> Self {
        if authority.speaks_for_composition() {
            Self::Executor
        } else {
            Self::QuiescedCandidate
        }
    }

    /// The role of the launch `runtime` was bootstrapped for: the same
    /// declared composition authority, as the runtime keeps it.
    fn of_runtime(runtime: &UnifiedRuntime) -> Self {
        if runtime.speaks_for_composition() {
            Self::Executor
        } else {
            Self::QuiescedCandidate
        }
    }
}

/// Attach a gateway's state-dir schedule tools under its launch's firing role.
///
/// The tools land in `builder`'s default schedule-tools slot exactly as
/// [`crate::schedule_wiring::attach_schedule_tools_with_identity_targets_reporting`]
/// installs them. A [`ScheduleFiringRole::QuiescedCandidate`] quiesces their
/// write gate before this returns, so no member built or resumed against the
/// slot ever sees a candidate accept a schedule change: the gate's pending
/// state alone would still pass `pause` and `delete`.
/// [`spawn_gateway_schedule_host`] quiesces the same binding again.
pub(crate) fn attach_gateway_schedule_tools(
    builder: &meerkat::FactoryAgentBuilder,
    state_dir: &Path,
    firing_role: ScheduleFiringRole,
) -> Result<crate::schedule_wiring::AttachedScheduleTools, String> {
    let tools = crate::schedule_wiring::attach_schedule_tools_with_identity_targets_reporting(
        builder, state_dir,
    )?;
    if firing_role == ScheduleFiringRole::QuiescedCandidate {
        tools.firing_host_binding.quiesce_for_candidate();
    }
    Ok(tools)
}

/// Everything [`spawn_gateway_schedule_host`] consumes.
///
/// A struct rather than a long argument list because the two binaries built
/// their tuples in DIFFERENT field orders: `rpc_gateway` puts the
/// `MeerkatMachine` adapter fourth, right after the session service, while
/// `meta_gateway`'s `ScheduleHostInputs` alias has no adapter at all and a
/// later `.map` APPENDS it last. That is exactly the kind of divergence that
/// silently swaps two same-typed arguments.
pub struct GatewayScheduleHostInputs<B: SessionAgentBuilder + 'static> {
    pub schedule_service: ScheduleService,
    /// The CONCRETE persistent service: the runtime-backed firing host needs
    /// the typed form, not the erased `dyn MobSessionService` the bootstrap
    /// spec consumes.
    pub session_service: Arc<PersistentSessionService<B>>,
    pub runtime_adapter: Arc<MeerkatMachine>,
    pub schedule_store_path: PathBuf,
    pub firing_host_binding: ScheduleFiringHostBinding,
    /// Host-runnable targets. `rpc_gateway` composes the steward dream plus
    /// SDK-declared runnables here; `meta_gateway` has none.
    pub runnable_host: Option<Arc<dyn ScheduleRunnableHost>>,
    pub workgraph_service: Option<WorkGraphService>,
    pub owner_id: String,
}

/// Point the mob-target registry at the live mob state and repair persisted
/// resumable-session schedules to identity mob targets.
///
/// Split out from [`spawn_gateway_schedule_host`] deliberately:
/// `rpc_gateway` performs steward-dream registration BETWEEN this step and
/// the host spawn, and folding both into one call would have reordered a
/// durable-store boot sequence to no benefit. Returns the mob state so the
/// caller can hand it to the host spawn.
///
/// A runtime bootstrapped for a candidate launch (one that does not speak
/// for its composition) only points the registry at the mob state: the
/// repair rewrites stored schedules, which belongs to the authoritative boot.
pub async fn adopt_schedule_mob_targets(
    runtime: &UnifiedRuntime,
    schedule_service: &ScheduleService,
    mob_target_registry: &ScheduleMobTargetRegistry,
) -> Option<Arc<MobMcpState>> {
    let mob_state = runtime.mob_runtime().agent_mob_mcp_state();
    // The registry also adopts who the runtime's members are private to:
    // the agent schedule tools judge private targets and hide private
    // members' schedules with it. The host states its default mob here: the
    // runtime's own wrapper is its launch mob's.
    let launch = runtime.mob_runtime();
    let default_mob = crate::member_key::DefaultMob::new(launch.handle().mob_id().clone());
    mob_target_registry.adopt_mob_runtime(launch, &default_mob);
    if ScheduleFiringRole::of_runtime(runtime) == ScheduleFiringRole::QuiescedCandidate {
        return mob_state;
    }
    // From here on the schedules that target a member private to a person
    // end with it, the ends the runtime saw before this point included. A
    // candidate launch, above, follows none: it deletes nothing.
    runtime
        .mob_runtime()
        .private_owners()
        .follow_member_ends(Arc::new(
            crate::schedule_wiring::EndedPrivateMemberSchedules::new(
                schedule_service.clone(),
                default_mob,
            )
            .reading(runtime.mob_runtime().private_owners())
            .reading_the_roster_of(runtime.mob_runtime().handle().read_handle()),
        ))
        .await;
    // Only the launch that speaks for its composition hands its runtime the
    // release of a mob's schedules: a create under a mob's id then ends the
    // schedules that name that id before the mob exists. A candidate
    // launch, above, declares its schedules and never binds the release, so
    // it refuses such a create and ends no schedule.
    runtime.mob_runtime().mob_schedules().bind(Arc::new(
        crate::schedule_wiring::MobAgentSchedules::new(
            schedule_service.clone(),
            mob_target_registry.clone(),
        ),
    ));
    match crate::schedule_wiring::repair_resumable_session_targets_to_mob_members(
        schedule_service,
        mob_target_registry,
    )
    .await
    {
        Ok(repaired) if repaired > 0 => {
            tracing::info!(
                repaired,
                "repaired persisted resumable-session schedules to identity mob targets"
            );
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(
                error = %error,
                "failed to repair persisted resumable-session schedules to identity mob targets",
            );
        }
    }
    mob_state
}

/// Spawn the resident claim watchdog and the runtime-backed schedule firing
/// host, bind the firing-intent write gate if the host came up, and report
/// one observed verdict about the pipeline.
///
/// Both gateways ran byte-identical versions of this block, including every
/// log string. The only behavioural difference was the runnable host, which
/// is now the named [`GatewayScheduleHostInputs::runnable_host`] field.
///
/// Ordering is load-bearing and preserved exactly: the watchdog contract is
/// logged BEFORE the watchdog is spawned, `firing_host_binding.bind()`
/// happens only AFTER the host is confirmed up (binding earlier would admit
/// firing-intent writes into a store nothing local drains), and the probe
/// runs only on the bound path.
///
/// A runtime bootstrapped for a candidate launch (one that does not speak for
/// its composition) spawns nothing: no firing host, so no executor lease, no
/// tick and no host runnable fired, and no claim watchdog, whose stall
/// verdicts would describe work the candidate must leave alone. It quiesces
/// the write gate and returns no host, with a watchdog handle whose task has
/// already ended.
pub async fn spawn_gateway_schedule_host<B: SessionAgentBuilder + 'static>(
    runtime: &UnifiedRuntime,
    mob_state: Option<Arc<MobMcpState>>,
    inputs: GatewayScheduleHostInputs<B>,
) -> (Option<ScheduleHostHandle>, tokio::task::JoinHandle<()>) {
    let GatewayScheduleHostInputs {
        schedule_service,
        session_service,
        runtime_adapter,
        schedule_store_path,
        firing_host_binding,
        runnable_host,
        workgraph_service,
        owner_id,
    } = inputs;
    // The Console's schedule editor (`crate::console_schedules`) lists the
    // console schedules of this service on every launch, and writes them
    // while the firing host below drains it.
    runtime
        .mob_runtime()
        .console_schedules()
        .attach(schedule_service.clone(), firing_host_binding.clone());
    if ScheduleFiringRole::of_runtime(runtime) == ScheduleFiringRole::QuiescedCandidate {
        firing_host_binding.quiesce_for_candidate();
        tracing::info!(
            "schedule firing quiesced for this candidate launch: no schedule firing host runs, so \
             no executor lease is taken and no occurrence is planned, claimed or misfired here; \
             due occurrences stay pending for the authoritative gateway, and schedule tool \
             changes are refused"
        );
        return (None, tokio::spawn(async {}));
    }
    // Both gateways can inherit a due dream from a previous launch. Only
    // the executor may pause it, before the driver can claim an occurrence.
    if let Err(error) =
        crate::schedule_wiring::pause_absent_steward(&schedule_service, runnable_host.as_deref())
            .await
    {
        tracing::error!(%error, "failed to reconcile disabled steward schedules");
    }
    // The firing driver discards its own tick errors upstream, so the claim
    // watchdog is the only thing that turns "everything stays pending
    // forever" into a row-level diagnosis.
    //
    // Stated as a RESIDENT LIVENESS CONTRACT rather than a promise about a
    // future log line: the handle returned below is held for the process
    // lifetime, and these are the numbers it holds the pipeline to. A reader
    // who greps the boot log now learns the cadence and the overdue
    // threshold instead of learning that a watchdog exists.
    let watchdog_config = ScheduleClaimWatchdogConfig::default();
    tracing::info!(
        poll_interval_secs = watchdog_config.poll_interval.as_secs(),
        overdue_threshold_secs = watchdog_config.overdue_threshold.as_secs(),
        heartbeat_polls = watchdog_config.heartbeat_polls,
        "schedule claim watchdog resident: probes the firing pipeline on this cadence, ERROR on \
         a new or changed stall report, WARN heartbeat while it persists, INFO on recovery"
    );
    let watchdog = crate::schedule_wiring::spawn_schedule_claim_watchdog(
        schedule_service.clone(),
        schedule_store_path.clone(),
        watchdog_config,
    );
    let schedule_service_for_probe = schedule_service.clone();
    // A fire addressed to a name, a member's or a Console caller's, is not
    // delivered when the schedule was made for a member private to a person
    // that has ended since, and is kept undelivered where the launch's
    // record cannot say who held the name then.
    let ended_holders = crate::schedule_wiring::EndedHolderFires::new(
        runtime.mob_runtime().private_owners(),
        crate::member_key::DefaultMob::new(runtime.mob_runtime().handle().mob_id().clone()),
    )
    .over_host_mobs(runtime.mob_resolver());
    // Console schedules fire through the Console's own send path, as their
    // sender (`crate::console_schedules`). The send path finds the member
    // it sends to itself, and has the fire read again against that member.
    let runnable_host = crate::console_schedules::with_console_schedule_runnable(
        runnable_host,
        runtime.console_schedule_doors(),
        Some(crate::schedule_wiring::LaneFires::new(
            ended_holders.clone(),
            schedule_service.clone(),
        )),
    );
    let runnable_host = crate::schedule_wiring::guard_console_schedule_fires(
        runnable_host,
        ended_holders.clone(),
        schedule_service.clone(),
    );
    // A fire for a member of another mob this host serves is delivered
    // through that mob's own internal lane: the host resolves the mob at
    // the fire, with the resolver its request doors use.
    let schedule_host = crate::schedule_wiring::spawn_schedule_host_over_host_mobs(
        session_service,
        runtime_adapter,
        schedule_service,
        mob_state,
        runtime.mob_handle(),
        runtime.identity_runtime_ref().cloned(),
        Some(runtime.mob_resolver()),
        Some(ended_holders),
        Some(runnable_host),
        workgraph_service,
        owner_id,
    );
    if schedule_host.is_some() {
        // The firing host now drains the store: firing-intent schedule writes
        // (create/update/resume) are admissible from here on (Bug C stopgap -
        // the gate refused them until this point).
        firing_host_binding.bind();
        // One probe NOW, with the host up, so the boot log carries an
        // observed verdict about the firing pipeline instead of a claim about
        // a watchdog that has not ticked yet. Deliberately WARN, not ERROR,
        // for a stall found here: a gateway that was down across a due time
        // legitimately restarts with a backlog the host has not drained yet.
        // The resident watchdog above is what escalates - if the same report
        // is still there on its cadence, it is a real stall and it says so at
        // ERROR.
        crate::schedule_wiring::probe_schedule_firing_pipeline(
            &schedule_service_for_probe,
            &schedule_store_path,
            watchdog_config.overdue_threshold,
        )
        .await
        .log_at_boot(watchdog_config);
    } else {
        // Present-state verdict, not a prediction: the host is NOT running,
        // and the write gate is therefore still closed. Both halves are
        // observed facts at this point in boot.
        tracing::warn!(
            "schedule host did not spawn over the attached schedule store: no firing driver is \
             running in this gateway, and the firing-intent write gate is consequently still \
             closed, so create/update/resume are being refused rather than accepted durably"
        );
        // The old tail of that sentence ("into a store nothing drains")
        // generalized a process-local fact to the whole store. meerkat 0.8.22
        // lets the store answer that question itself: the executor lease is
        // singular per realm store, so the holder (if any) is named rather
        // than guessed at. It is one instantaneous read, not a liveness
        // verdict - a peer mid-restart reads vacant, and a crashed
        // predecessor still reads held until its lease expires, so each arm
        // below says what it actually proves. Read only: the observation
        // carries no bearer token and cannot take firing authority away from
        // whoever holds it.
        match crate::schedule_wiring::observe_schedule_firing_authority(&schedule_service_for_probe)
            .await
        {
            // Bound as `holder_id`, not `owner_id`, for readability only -
            // shadowing the moved-from `owner_id` input would compile fine,
            // but this arm reports ANOTHER process's identity, and neither
            // original call site had a name that could be confused with it
            // in scope here (they used `schedule_owner_id` / `runtime_id`).
            // The log FIELD name is unchanged, so the envelope is identical.
            crate::schedule_wiring::ScheduleFiringAuthority::Held {
                owner_id: holder_id,
                fencing_token,
                expires_in_secs,
            } => tracing::warn!(
                executor_owner_id = %holder_id,
                fencing_token,
                lease_expires_in_secs = expires_in_secs,
                "the schedule store itself reports SOME process holding the realm's singular \
                 firing authority, so durable schedules may still be drained elsewhere; note the \
                 holder can also be this deployment's own crashed predecessor, whose lease stays \
                 live until it expires, so check the owner id and expiry above before concluding \
                 anything is actually draining. This gateway's firing-intent write gate stays \
                 closed either way: it gates on a LOCAL host"
            ),
            crate::schedule_wiring::ScheduleFiringAuthority::Vacant => tracing::warn!(
                "the schedule store itself reports its firing authority vacant AT THIS INSTANT: \
                 no process holds the executor lease. A peer gateway mid-restart is vacant only \
                 until its first tick, so this is proof of an unattended store only if it \
                 persists - the resident claim watchdog is what escalates once durable work \
                 actually goes unclaimed"
            ),
            crate::schedule_wiring::ScheduleFiringAuthority::Unobservable { detail } => {
                tracing::warn!(
                    %detail,
                    "the schedule store cannot report firing authority, so whether any other \
                     process drains this store is unknown from here"
                );
            }
        }
    }
    (schedule_host, watchdog)
}

#[cfg(test)]
#[cfg(any(not(feature = "unit-split"), feature = "unit-part-1"))]
mod tests {
    use super::*;
    use crate::test_store_dump::every_table_of;

    async fn console_drain_test_composition(
        directory: &tempfile::TempDir,
        profile: GatewayCompatibilityProfile,
    ) -> Result<GatewayComposition<BootstrappedGateway>, Box<dyn std::error::Error>> {
        console_drain_test_composition_with(directory, profile, None).await
    }

    /// [`console_drain_test_composition`], its mob running `workgraph`.
    async fn console_drain_test_composition_with(
        directory: &tempfile::TempDir,
        profile: GatewayCompatibilityProfile,
        workgraph: Option<meerkat::WorkGraphService>,
    ) -> Result<GatewayComposition<BootstrappedGateway>, Box<dyn std::error::Error>> {
        console_drain_test_composition_over(
            directory,
            profile,
            workgraph,
            Arc::new(InMemoryMetadataStore::new()),
        )
        .await
    }

    /// [`console_drain_test_composition_with`], keeping its metadata in
    /// `metadata` (the console profile through
    /// [`GatewayRuntimeBootstrapPlan::with_persistent_metadata`]).
    async fn console_drain_test_composition_over(
        directory: &tempfile::TempDir,
        profile: GatewayCompatibilityProfile,
        workgraph: Option<meerkat::WorkGraphService>,
        metadata: Arc<dyn PersistentMetadataStore>,
    ) -> Result<GatewayComposition<BootstrappedGateway>, Box<dyn std::error::Error>> {
        console_drain_test_composition_as(
            directory,
            profile,
            workgraph,
            metadata,
            CompositionAuthority::Authoritative,
        )
        .await
    }

    /// [`console_drain_test_composition_over`], for a launch of the given
    /// composition authority: one that speaks for its composition, as every
    /// other fixture here is, or one that does not (a candidate).
    async fn console_drain_test_composition_as(
        directory: &tempfile::TempDir,
        profile: GatewayCompatibilityProfile,
        workgraph: Option<meerkat::WorkGraphService>,
        metadata: Arc<dyn PersistentMetadataStore>,
        authority: CompositionAuthority,
    ) -> Result<GatewayComposition<BootstrappedGateway>, Box<dyn std::error::Error>> {
        let (spec, config) = console_drain_test_launch(directory, workgraph, authority)?;
        let plan = match profile {
            GatewayCompatibilityProfile::ConsoleHttp => {
                GatewayRuntimeBootstrapPlan::console_http(spec, config, Duration::from_secs(10))
                    .with_persistent_metadata(metadata)
            }
            GatewayCompatibilityProfile::StdioRpc => GatewayRuntimeBootstrapPlan::stdio_rpc(
                spec,
                config,
                Vec::new(),
                Duration::from_secs(10),
                RuntimeOptions::default(),
                metadata,
            ),
        };
        Ok(GatewayComposition::prepare(profile, plan)
            .bootstrap()
            .await?)
    }

    /// The mob and the module configuration of a launch of the given
    /// composition authority, as [`console_drain_test_composition_as`]
    /// launches them.
    fn console_drain_test_launch(
        directory: &tempfile::TempDir,
        workgraph: Option<meerkat::WorkGraphService>,
        authority: CompositionAuthority,
    ) -> Result<(MobBootstrapSpec, MetaConfig), Box<dyn std::error::Error>> {
        let session_path = directory.path().join("sessions");
        std::fs::create_dir_all(&session_path)?;
        let service: Arc<dyn meerkat_mob::MobSessionService> =
            Arc::new(meerkat::build_ephemeral_service(
                meerkat::AgentFactory::new(&session_path),
                meerkat::Config::default(),
                1,
            ));
        // Every composition gets its own mob id. In-process `cargo test` runs
        // these tests concurrently in one process, and the comms participant
        // registry is process-wide, so a shared id fails the second bootstrap
        // with ParticipantNameOccupied (#480).
        let mob_id = format!("gateway-console-drain-{}", uuid::Uuid::new_v4().simple());
        // A mob spawns only members whose profile has comms on.
        let definition = meerkat_mob::MobDefinition::from_toml(&format!(
            "[mob]\nid = \"{mob_id}\"\n\n[profiles.worker]\nmodel = \"gpt-5.5\"\n\n\
             [profiles.worker.tools]\ncomms = true\n"
        ))?;
        let spec = MobBootstrapSpec::new(definition, meerkat_mob::MobStorage::in_memory(), service)
            .with_options(crate::mob_handle_runtime::MobBootstrapOptions {
                allow_ephemeral_sessions: true,
                notify_orchestrator_on_resume: true,
                default_llm_client: Some(Arc::new(meerkat_client::TestClient::for_provider(
                    meerkat_core::Provider::OpenAI,
                ))),
            })
            .with_workgraph_service(workgraph)
            .with_composition_authority(authority);
        let config = MetaConfig {
            modules: Vec::new(),
            discovery: crate::types::DiscoverySpec {
                namespace: mob_id,
                modules: Vec::new(),
            },
            pre_spawn: Vec::new(),
        };
        Ok((spec, config))
    }

    /// An R3 gating request that waits for approval.
    fn gated(action: &str) -> crate::runtime::GatingEvaluateRequest {
        crate::runtime::GatingEvaluateRequest {
            action: action.to_string(),
            actor_id: "worker".to_string(),
            risk_tier: crate::runtime::GatingRiskTier::R3,
            rationale: None,
            requested_approver: None,
            approval_recipient: None,
            approval_channel: None,
            approval_timeout_ms: Some(600_000),
            entity: None,
            topic: None,
        }
    }

    /// The `retention` a `meta/gating/audit` read on the stdio surface
    /// reports.
    async fn gating_audit_retention(
        runtime: &UnifiedRuntime,
    ) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/gating/audit",
            "params": { "limit": 1 },
        });
        let answer = crate::rpc::handle_unified_rpc_json(
            runtime,
            &request.to_string(),
            Duration::from_secs(5),
            None,
            None,
        )
        .await;
        let answer: serde_json::Value = serde_json::from_str(&answer)?;
        Ok(answer["result"]["retention"].clone())
    }

    /// The stock gateways keep the gating owner's state in the realm's
    /// metadata store, in both profiles: the approval a gateway left pending
    /// and the decision it recorded are there after a restart, and after the
    /// next one, and its gating audit reads report `durable` retention.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn gating_state_survives_restart() -> Result<(), Box<dyn std::error::Error>> {
        for profile in [
            GatewayCompatibilityProfile::StdioRpc,
            GatewayCompatibilityProfile::ConsoleHttp,
        ] {
            let directory = tempfile::tempdir()?;
            let metadata: Arc<dyn PersistentMetadataStore> =
                Arc::new(crate::runtime::SqliteMetadataStore::open(
                    directory.path().join("meta_metadata.sqlite3"),
                )?);
            let first = console_drain_test_composition_over(
                &directory,
                profile,
                None,
                Arc::clone(&metadata),
            )
            .await?;
            let waiting = first
                .runtime()
                .evaluate_gating_action(gated("deploy"))
                .await
                .pending_id
                .ok_or("an R3 action waits for approval")?;
            let decided = first
                .runtime()
                .evaluate_gating_action(gated("rollback"))
                .await
                .pending_id
                .ok_or("an R3 action waits for approval")?;
            first
                .runtime()
                .decide_gating_action(crate::runtime::GatingDecideRequest {
                    pending_id: decided.clone(),
                    approver_id: "ops-approver".to_string(),
                    decision: crate::runtime::GatingDecision::Approve,
                    reason: None,
                })
                .await
                .map_err(|error| format!("{error:?}"))?;
            let _ = first.runtime().shutdown().await;
            drop(first);

            for restart in 1..=2 {
                let next = console_drain_test_composition_over(
                    &directory,
                    profile,
                    None,
                    Arc::clone(&metadata),
                )
                .await?;
                let pending = next.runtime().list_gating_pending().await;
                assert_eq!(
                    pending
                        .iter()
                        .map(|entry| entry.pending_id.clone())
                        .collect::<Vec<_>>(),
                    vec![waiting.clone()],
                    "{profile:?} restart {restart}: the pending approval survived"
                );
                let audit = next.runtime().gating_audit_entries(512).await;
                assert!(
                    audit.iter().any(|entry| {
                        entry.pending_id.as_deref() == Some(decided.as_str())
                            && entry.event_type == "approval_decided"
                    }),
                    "{profile:?} restart {restart}: the recorded decision survived: {audit:#?}"
                );
                assert_eq!(
                    gating_audit_retention(next.runtime()).await?,
                    serde_json::json!("durable"),
                    "{profile:?} restart {restart}"
                );
                let _ = next.runtime().shutdown().await;
            }
        }
        Ok(())
    }

    /// A withdrawal reaches the stored gating state without a shutdown, and
    /// after a restart, and after the next one, the withdrawn request stays
    /// withdrawn: it is not offered, its `request_withdrawn` record is there,
    /// and deciding it is refused.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn gating_state_survives_restart_after_a_withdrawal()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let metadata: Arc<dyn PersistentMetadataStore> =
            Arc::new(crate::runtime::SqliteMetadataStore::open(
                directory.path().join("meta_metadata.sqlite3"),
            )?);
        let first = console_drain_test_composition_over(
            &directory,
            GatewayCompatibilityProfile::StdioRpc,
            None,
            Arc::clone(&metadata),
        )
        .await?;
        let waiting = first
            .runtime()
            .evaluate_gating_action(gated("deploy"))
            .await
            .pending_id
            .ok_or("an R3 action waits for approval")?;
        let withdrawn = first
            .runtime()
            .evaluate_gating_action(gated("rollback"))
            .await
            .pending_id
            .ok_or("an R3 action waits for approval")?;
        first
            .runtime()
            .withdraw_gating_action(crate::runtime::GatingWithdrawRequest {
                pending_id: withdrawn.clone(),
                reason: Some("obsolete".to_string()),
            })
            .await
            .map_err(|error| format!("{error:?}"))?;
        // The change writer stores the withdrawal before any shutdown.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut written = false;
        while tokio::time::Instant::now() < deadline {
            if let Some(document) = metadata
                .realm_document("gating/state")
                .await
                .map_err(|error| format!("{error}"))?
            {
                let snapshot: crate::runtime::GatingStateSnapshot =
                    serde_json::from_str(&document)?;
                if snapshot
                    .pending
                    .iter()
                    .all(|entry| entry.pending_id != withdrawn)
                    && snapshot.audit.iter().any(|entry| {
                        entry.pending_id.as_deref() == Some(withdrawn.as_str())
                            && entry.event_type == "request_withdrawn"
                    })
                {
                    written = true;
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(written, "the withdrawal was written before any shutdown");
        let _ = first.runtime().shutdown().await;
        drop(first);

        for restart in 1..=2 {
            let next = console_drain_test_composition_over(
                &directory,
                GatewayCompatibilityProfile::StdioRpc,
                None,
                Arc::clone(&metadata),
            )
            .await?;
            let pending = next.runtime().list_gating_pending().await;
            assert_eq!(
                pending
                    .iter()
                    .map(|entry| entry.pending_id.clone())
                    .collect::<Vec<_>>(),
                vec![waiting.clone()],
                "restart {restart}: only the open request is offered"
            );
            let audit = next.runtime().gating_audit_entries(512).await;
            assert!(
                audit.iter().any(|entry| {
                    entry.pending_id.as_deref() == Some(withdrawn.as_str())
                        && entry.event_type == "request_withdrawn"
                }),
                "restart {restart}: the withdrawal survived: {audit:#?}"
            );
            let decided = next
                .runtime()
                .decide_gating_action(crate::runtime::GatingDecideRequest {
                    pending_id: withdrawn.clone(),
                    approver_id: "ops-lead".to_string(),
                    decision: crate::runtime::GatingDecision::Approve,
                    reason: None,
                })
                .await;
            assert!(
                matches!(
                    decided,
                    Err(crate::runtime::GatingDecideError::UnknownPendingId(_))
                ),
                "restart {restart}: {decided:?}"
            );
            let _ = next.runtime().shutdown().await;
        }
        Ok(())
    }

    /// A stock gateway whose metadata store keeps nothing across restarts
    /// keeps gating in memory, and its gating audit reads say so.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn gating_audit_reports_process_retention_on_an_ephemeral_store()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let composition =
            console_drain_test_composition(&directory, GatewayCompatibilityProfile::StdioRpc)
                .await?;
        assert_eq!(
            gating_audit_retention(composition.runtime()).await?,
            serde_json::json!("process")
        );
        let _ = composition.runtime().shutdown().await;
        Ok(())
    }

    /// A stored gating state this build cannot read is left byte for byte,
    /// through gating changes and a shutdown, and the audit reads say
    /// `process`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn unreadable_gating_state_is_never_overwritten() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let metadata: Arc<dyn PersistentMetadataStore> =
            Arc::new(crate::runtime::SqliteMetadataStore::open(
                directory.path().join("meta_metadata.sqlite3"),
            )?);
        metadata
            .set_realm_document("gating/state", Some("{not a snapshot"))
            .await
            .map_err(|error| format!("{error}"))?;
        let composition = console_drain_test_composition_over(
            &directory,
            GatewayCompatibilityProfile::StdioRpc,
            None,
            Arc::clone(&metadata),
        )
        .await?;
        let _pending = composition
            .runtime()
            .evaluate_gating_action(gated("deploy"))
            .await;
        assert_eq!(
            gating_audit_retention(composition.runtime()).await?,
            serde_json::json!("process")
        );
        let _ = composition.runtime().shutdown().await;
        assert_eq!(
            metadata
                .realm_document("gating/state")
                .await
                .map_err(|error| format!("{error}"))?
                .as_deref(),
            Some("{not a snapshot")
        );
        Ok(())
    }

    /// The gating state's writer follows a gating change without a shutdown:
    /// the pending approval reaches the stored state while the gateway still
    /// runs.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn gating_change_is_written_without_a_shutdown() -> Result<(), Box<dyn std::error::Error>>
    {
        let directory = tempfile::tempdir()?;
        let metadata: Arc<dyn PersistentMetadataStore> =
            Arc::new(crate::runtime::SqliteMetadataStore::open(
                directory.path().join("meta_metadata.sqlite3"),
            )?);
        let composition = console_drain_test_composition_over(
            &directory,
            GatewayCompatibilityProfile::StdioRpc,
            None,
            Arc::clone(&metadata),
        )
        .await?;
        let pending = composition
            .runtime()
            .evaluate_gating_action(gated("deploy"))
            .await
            .pending_id
            .ok_or("an R3 action waits for approval")?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut written = false;
        while tokio::time::Instant::now() < deadline {
            if metadata
                .realm_document("gating/state")
                .await
                .map_err(|error| format!("{error}"))?
                .is_some_and(|document| document.contains(&pending))
            {
                written = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            written,
            "the pending approval was written before any shutdown"
        );
        let _ = composition.runtime().shutdown().await;
        Ok(())
    }

    /// What the gating owner's clock reads now: the time it judges a
    /// deadline by.
    fn gating_clock_ms() -> u64 {
        let wall_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| {
                u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
            });
        crate::runtime::entry_time_ms(wall_ms)
    }

    /// Wait until the gating owner's clock is past `deadline_ms`.
    async fn wait_past(deadline_ms: u64) {
        while gating_clock_ms() <= deadline_ms {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    /// The answer of the stdio RPC `method` with `params` on `runtime`.
    async fn stdio_rpc(
        runtime: &UnifiedRuntime,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, Box<dyn std::error::Error>> {
        let request = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params,
        });
        let answer = crate::rpc::handle_unified_rpc_json(
            runtime,
            &request.to_string(),
            Duration::from_secs(5),
            None,
            None,
        )
        .await;
        Ok(serde_json::from_str(&answer)?)
    }

    /// Every read of the gating state a caller has: the pending approvals
    /// and the audit, through the runtime and over the stdio RPC. On a
    /// launch that speaks for its composition each of them applies the
    /// deadlines that passed before it.
    async fn read_the_gating_state(
        runtime: &UnifiedRuntime,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let _ = runtime.list_gating_pending().await;
        let _ = runtime.gating_audit_entries(512).await;
        let _ = runtime.gating_audit_after(None).await;
        for (method, params) in [
            ("meta/gating/pending", serde_json::json!({})),
            ("meta/gating/audit", serde_json::json!({ "limit": 500 })),
        ] {
            let answer = stdio_rpc(runtime, method, params).await?;
            if answer.get("result").is_none_or(serde_json::Value::is_null) {
                return Err(format!("{method} was not answered: {answer}").into());
            }
        }
        Ok(())
    }

    /// The gating state a launch left in a metadata store, with two
    /// approvals pending ([`stored_gating_state`]).
    struct StoredGatingState {
        metadata: Arc<dyn PersistentMetadataStore>,
        /// The store's file.
        path: std::path::PathBuf,
        /// The approval whose deadline has passed.
        overdue: String,
        /// The approval whose deadline is still ahead.
        due_later: String,
        /// The deadline of `due_later`, by the gating owner's clock.
        due_later_at_ms: u64,
    }

    impl StoredGatingState {
        /// The gating state the store holds now.
        async fn stored(
            &self,
        ) -> Result<crate::runtime::GatingStateSnapshot, Box<dyn std::error::Error>> {
            let document = self
                .metadata
                .realm_document(crate::gating_persistence::GATING_STATE_DOCUMENT)
                .await
                .map_err(|error| format!("{error}"))?
                .ok_or("the store holds a gating state")?;
            Ok(serde_json::from_str(&document)?)
        }
    }

    /// A metadata store in `directory` that holds the gating state a launch
    /// which speaks for its composition left at its shutdown: two approvals
    /// pending, one whose deadline has passed and one whose deadline is
    /// `due_in` ahead.
    ///
    /// The launch raises both with a deadline far ahead, so neither passes
    /// while it runs. The two deadlines are then set in the stored state
    /// itself: the owner judges a deadline by the wall clock and takes no
    /// timeout below a second, so a deadline the launch set itself could
    /// pass while it still runs.
    async fn stored_gating_state(
        directory: &tempfile::TempDir,
        profile: GatewayCompatibilityProfile,
        due_in: Duration,
    ) -> Result<StoredGatingState, Box<dyn std::error::Error>> {
        let path = directory.path().join("meta_metadata.sqlite3");
        let metadata: Arc<dyn PersistentMetadataStore> =
            Arc::new(crate::runtime::SqliteMetadataStore::open(&path)?);
        let first =
            console_drain_test_composition_over(directory, profile, None, Arc::clone(&metadata))
                .await?;
        let overdue = first
            .runtime()
            .evaluate_gating_action(gated("deploy"))
            .await
            .pending_id
            .ok_or("an R3 action waits for approval")?;
        let due_later = first
            .runtime()
            .evaluate_gating_action(gated("rollback"))
            .await
            .pending_id
            .ok_or("an R3 action waits for approval")?;
        let _ = first.runtime().shutdown().await;
        drop(first);

        let mut state = StoredGatingState {
            metadata,
            path,
            overdue,
            due_later,
            due_later_at_ms: 0,
        };
        let mut stored = state.stored().await?;
        let now_ms = gating_clock_ms();
        state.due_later_at_ms =
            now_ms.saturating_add(u64::try_from(due_in.as_millis()).unwrap_or(u64::MAX));
        for entry in &mut stored.pending {
            entry.deadline_at_ms = if entry.pending_id == state.overdue {
                entry.created_at_ms
            } else {
                state.due_later_at_ms
            };
        }
        // The ledger binds the deadline and the immutable request together.
        // Move both for this fixture without changing the approval's origin.
        stored.sync_deadlines_for_test();
        if stored.pending.len() != 2 {
            return Err(format!("two approvals are pending: {:?}", stored.pending).into());
        }
        state
            .metadata
            .set_realm_document(
                crate::gating_persistence::GATING_STATE_DOCUMENT,
                Some(&serde_json::to_string(&stored)?),
            )
            .await
            .map_err(|error| format!("{error}"))?;
        Ok(state)
    }

    /// The `timeout_fallback` rows of the approval `pending_id` in `audit`.
    fn timeouts_of<'a>(
        audit: &'a [crate::runtime::GatingAuditEntry],
        pending_id: &str,
    ) -> Vec<&'a crate::runtime::GatingAuditEntry> {
        audit
            .iter()
            .filter(|entry| {
                entry.event_type == "timeout_fallback"
                    && entry.pending_id.as_deref() == Some(pending_id)
            })
            .collect()
    }

    /// What `runtime`'s gating reads show: the approvals it holds pending
    /// and every audit row it retains, each in the owner's order.
    async fn shown_gating_state(
        runtime: &UnifiedRuntime,
    ) -> (
        Vec<crate::runtime::GatingPendingEntry>,
        Vec<crate::runtime::GatingAuditEntry>,
    ) {
        (
            runtime.list_gating_pending().await,
            runtime.gating_audit_after(None).await.entries,
        )
    }

    /// A launch that does not speak for its composition (a candidate) reads
    /// the stored gating state and changes none of it, in both profiles.
    /// Over a state with one approval past its deadline and one whose
    /// deadline passes while the candidate runs, its reads show what the
    /// store holds, before that deadline and after it: both approvals
    /// pending, and no timeout of either. And every table of the metadata
    /// store holds after the candidate's shutdown, row for row, what it
    /// held before the candidate.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_candidate_launch_leaves_the_stored_gating_state_as_it_found_it()
    -> Result<(), Box<dyn std::error::Error>> {
        for profile in [
            GatewayCompatibilityProfile::StdioRpc,
            GatewayCompatibilityProfile::ConsoleHttp,
        ] {
            let directory = tempfile::tempdir()?;
            let state =
                stored_gating_state(&directory, profile, Duration::from_millis(1_500)).await?;
            let before = every_table_of(&state.path)?;
            let stored = state.stored().await?;
            let as_stored = (stored.pending, stored.audit);

            let candidate = console_drain_test_composition_as(
                &directory,
                profile,
                None,
                Arc::clone(&state.metadata),
                CompositionAuthority::NonAuthoritative,
            )
            .await?;
            assert!(
                !candidate.runtime().speaks_for_composition(),
                "{profile:?}: the fixture's second launch is a candidate"
            );
            read_the_gating_state(candidate.runtime()).await?;
            let shown_at_start = shown_gating_state(candidate.runtime()).await;
            wait_past(state.due_later_at_ms).await;
            read_the_gating_state(candidate.runtime()).await?;
            let shown_after_the_deadline = shown_gating_state(candidate.runtime()).await;
            let _ = candidate.runtime().shutdown().await;
            drop(candidate);

            assert_eq!(
                (
                    shown_at_start,
                    shown_after_the_deadline,
                    every_table_of(&state.path)?
                ),
                (as_stored.clone(), as_stored, before),
                "{profile:?}: what a candidate's gating reads showed as it started and after \
                 the second deadline, and the metadata store after it (left), against the \
                 stored state and the store before it (right)"
            );
        }
        Ok(())
    }

    /// What the directory `root` holds, read from a copy of it so that the
    /// reading opens nothing in the directory itself: every file by its
    /// path, a SQLite database as every table with its rows
    /// ([`every_table_of`]), any other file as its bytes, a directory as
    /// itself. A database's `-wal` and `-shm` files are no entries of their
    /// own: what they hold is read through their database. A launch that
    /// writes nothing to a store and makes no file leaves this exactly as it
    /// was.
    fn whole_directory(
        root: &std::path::Path,
    ) -> Result<std::collections::BTreeMap<String, Vec<String>>, Box<dyn std::error::Error>> {
        fn copy(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
            std::fs::create_dir_all(to)?;
            for entry in std::fs::read_dir(from)? {
                let entry = entry?;
                let kind = entry.file_type()?;
                let target = to.join(entry.file_name());
                if kind.is_dir() {
                    copy(&entry.path(), &target)?;
                } else if kind.is_file() {
                    std::fs::copy(entry.path(), target)?;
                }
            }
            Ok(())
        }
        fn listed(
            folder: &std::path::Path,
            out: &mut Vec<std::path::PathBuf>,
        ) -> std::io::Result<()> {
            for entry in std::fs::read_dir(folder)? {
                let path = entry?.path();
                if path.is_dir() {
                    listed(&path, out)?;
                }
                out.push(path);
            }
            Ok(())
        }
        let held = tempfile::tempdir()?;
        copy(root, held.path())?;
        // Listed before a database of the copy is opened: the open may make
        // the database's `-wal` and `-shm` files beside it.
        let mut paths = Vec::new();
        listed(held.path(), &mut paths)?;
        let mut out = std::collections::BTreeMap::new();
        for path in paths {
            let name = path
                .strip_prefix(held.path())?
                .to_string_lossy()
                .into_owned();
            if path.is_dir() {
                out.insert(format!("{name}/"), vec!["directory".to_string()]);
            } else if !(name.ends_with("-wal") || name.ends_with("-shm")) {
                let bytes = std::fs::read(&path)?;
                if bytes.starts_with(b"SQLite format 3") {
                    let tables = every_table_of(&path)?
                        .into_iter()
                        .flat_map(|(table, rows)| {
                            rows.into_iter().map(move |row| format!("{table}: {row}"))
                        })
                        .collect();
                    out.insert(name, tables);
                } else {
                    out.insert(name, vec![format!("{} bytes: {bytes:?}", bytes.len())]);
                }
            }
        }
        Ok(out)
    }

    /// The whole directory of a composition holds after a candidate launch
    /// what it held before it, in both profiles: every file that was there,
    /// every row of every table of every SQLite file in it, and no file
    /// more. The directory is the one an authoritative composition of the
    /// same profile left, with a stored gating state in its metadata store.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_candidate_launch_leaves_the_whole_directory_as_it_found_it()
    -> Result<(), Box<dyn std::error::Error>> {
        for profile in [
            GatewayCompatibilityProfile::ConsoleHttp,
            GatewayCompatibilityProfile::StdioRpc,
        ] {
            let directory = tempfile::tempdir()?;
            let state =
                stored_gating_state(&directory, profile, Duration::from_millis(1_500)).await?;
            let before = whole_directory(directory.path())?;
            assert!(
                before
                    .iter()
                    .any(|(name, content)| name.ends_with(".sqlite3") && !content.is_empty()),
                "{profile:?}: the directory holds a store with rows before the candidate: {:?}",
                before.keys().collect::<Vec<_>>()
            );

            let candidate = console_drain_test_composition_as(
                &directory,
                profile,
                None,
                Arc::clone(&state.metadata),
                CompositionAuthority::NonAuthoritative,
            )
            .await?;
            assert!(
                !candidate.runtime().speaks_for_composition(),
                "{profile:?}: the fixture's second launch is a candidate"
            );
            read_the_gating_state(candidate.runtime()).await?;
            let _ = candidate.runtime().shutdown().await;
            drop(candidate);

            let after = whole_directory(directory.path())?;
            let mut differences: Vec<String> = before
                .iter()
                .filter_map(|(name, content)| match after.get(name) {
                    Some(now) if now == content => None,
                    Some(_) => Some(format!("changed: {name}")),
                    None => Some(format!("removed: {name}")),
                })
                .collect();
            differences.extend(
                after
                    .keys()
                    .filter(|name| !before.contains_key(*name))
                    .map(|name| format!("made: {name}")),
            );
            assert!(
                differences.is_empty(),
                "{profile:?}: a candidate launch changed its directory ({} entries before, {} \
                 after): {differences:#?}",
                before.len(),
                after.len()
            );
        }
        Ok(())
    }

    /// A candidate launch refuses `meta/gating/evaluate` in every tier,
    /// with or without an approval route, as `candidate_launch`: it records
    /// no evaluation, so it gives none. Its reads show the stored state
    /// after the refusals, and every table of the metadata store holds what
    /// it held before the candidate.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_candidate_launch_refuses_a_gating_evaluation_in_every_tier()
    -> Result<(), Box<dyn std::error::Error>> {
        let profile = GatewayCompatibilityProfile::StdioRpc;
        let directory = tempfile::tempdir()?;
        let state = stored_gating_state(&directory, profile, Duration::from_mins(10)).await?;
        let before = every_table_of(&state.path)?;
        let stored = state.stored().await?;

        let candidate = console_drain_test_composition_as(
            &directory,
            profile,
            None,
            Arc::clone(&state.metadata),
            CompositionAuthority::NonAuthoritative,
        )
        .await?;
        let mut answers = Vec::new();
        for risk_tier in ["R0", "R1", "R2", "R3"] {
            for routed in [false, true] {
                let mut params = serde_json::json!({
                    "action": "probe",
                    "actor_id": "worker",
                    "risk_tier": risk_tier,
                });
                if routed {
                    params["approval_recipient"] = serde_json::json!("approver");
                    params["approval_channel"] = serde_json::json!("operations");
                }
                let answer = stdio_rpc(candidate.runtime(), "meta/gating/evaluate", params).await?;
                answers.push((
                    risk_tier,
                    routed,
                    answer["error"]["code"].clone(),
                    answer["error"]["data"]["kind"].clone(),
                    answer["result"].clone(),
                ));
            }
        }
        let shown = shown_gating_state(candidate.runtime()).await;
        let _ = candidate.runtime().shutdown().await;
        drop(candidate);

        let refused: Vec<_> = ["R0", "R1", "R2", "R3"]
            .into_iter()
            .flat_map(|risk_tier| {
                [false, true].map(|routed| {
                    (
                        risk_tier,
                        routed,
                        serde_json::json!(-32047),
                        serde_json::json!("candidate_launch"),
                        serde_json::Value::Null,
                    )
                })
            })
            .collect();
        assert_eq!(
            (answers, shown, every_table_of(&state.path)?),
            (refused, (stored.pending, stored.audit), before),
            "the answer of each evaluation (tier, routed, error code, error kind, result), \
             what the candidate's gating reads showed after them, and the metadata store \
             after it (left), against a typed refusal of each, the stored state and the \
             store before it (right)"
        );
        Ok(())
    }

    /// A candidate launch over a metadata store that holds no gating state
    /// leaves it without one. An evaluation made in its own process, which
    /// no RPC refusal stands before, answers a safe draft whose reason is
    /// the candidate launch, and is recorded nowhere: the candidate's gating
    /// owner mints no gate identity.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_candidate_launch_writes_no_first_gating_state()
    -> Result<(), Box<dyn std::error::Error>> {
        let profile = GatewayCompatibilityProfile::StdioRpc;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("meta_metadata.sqlite3");
        let metadata: Arc<dyn PersistentMetadataStore> =
            Arc::new(crate::runtime::SqliteMetadataStore::open(&path)?);
        let before = every_table_of(&path)?;

        let candidate = console_drain_test_composition_as(
            &directory,
            profile,
            None,
            Arc::clone(&metadata),
            CompositionAuthority::NonAuthoritative,
        )
        .await?;
        read_the_gating_state(candidate.runtime()).await?;
        let evaluated = candidate
            .runtime()
            .evaluate_gating_action(gated("deploy"))
            .await;
        let shown = shown_gating_state(candidate.runtime()).await;
        let _ = candidate.runtime().shutdown().await;
        drop(candidate);

        assert_eq!(
            (
                evaluated.outcome,
                evaluated.pending_id,
                evaluated.fallback_reason,
                shown,
                every_table_of(&path)?
            ),
            (
                crate::runtime::GatingOutcome::SafeDraft,
                None,
                Some("candidate_launch".to_string()),
                (Vec::new(), Vec::new()),
                before
            ),
            "the answer of an evaluation in the candidate's process (outcome, pending id, \
             fallback reason), what its gating reads showed after it, and the metadata \
             store after it (left), against a safe draft that is recorded nowhere and the \
             store before it (right)"
        );
        Ok(())
    }

    /// A runtime a host builds with the library builder to keep its gating
    /// state (`keep_gating_state(true)`), launched as a candidate, reads the
    /// stored state as a stock gateway's candidate does: its reads show
    /// both approvals pending, the one past its deadline included, and the
    /// metadata store holds after it what it held before.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_candidate_built_to_keep_its_gating_state_reads_it_and_writes_none_of_it()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let state = stored_gating_state(
            &directory,
            GatewayCompatibilityProfile::StdioRpc,
            Duration::from_mins(10),
        )
        .await?;
        let before = every_table_of(&state.path)?;
        let stored = state.stored().await?;

        let (spec, config) =
            console_drain_test_launch(&directory, None, CompositionAuthority::NonAuthoritative)?;
        let candidate = Box::pin(
            UnifiedRuntime::builder()
                .mob_spec(spec)
                .module_config(config)
                .timeout(Duration::from_secs(10))
                .persistent_metadata(Arc::clone(&state.metadata))
                .keep_gating_state(true)
                .build(),
        )
        .await?;
        assert!(
            !candidate.speaks_for_composition(),
            "the built runtime is a candidate"
        );
        read_the_gating_state(&candidate).await?;
        let shown = shown_gating_state(&candidate).await;
        let _ = candidate.shutdown().await;
        drop(candidate);

        assert_eq!(
            (shown, every_table_of(&state.path)?),
            ((stored.pending, stored.audit), before),
            "what the built candidate's gating reads showed, and the metadata store after \
             it (left), against the stored state and the store before it (right)"
        );
        Ok(())
    }

    /// The launch that speaks for its composition applies, itself and once,
    /// each timeout a candidate before it left alone: after it neither
    /// approval is pending, the stored audit holds one `timeout_fallback`
    /// row for each, and that row is the speaking launch's own (its id
    /// carries that owner's epoch).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_launch_after_a_candidate_applies_each_timeout_itself_and_once()
    -> Result<(), Box<dyn std::error::Error>> {
        let profile = GatewayCompatibilityProfile::StdioRpc;
        let directory = tempfile::tempdir()?;
        let state = stored_gating_state(&directory, profile, Duration::from_millis(500)).await?;

        let candidate = console_drain_test_composition_as(
            &directory,
            profile,
            None,
            Arc::clone(&state.metadata),
            CompositionAuthority::NonAuthoritative,
        )
        .await?;
        wait_past(state.due_later_at_ms).await;
        read_the_gating_state(candidate.runtime()).await?;
        let _ = candidate.runtime().shutdown().await;
        drop(candidate);

        let next = console_drain_test_composition_over(
            &directory,
            profile,
            None,
            Arc::clone(&state.metadata),
        )
        .await?;
        let pending = next.runtime().list_gating_pending().await;
        assert!(
            pending.is_empty(),
            "both deadlines have passed: {pending:#?}"
        );
        let _ = next.runtime().shutdown().await;
        drop(next);

        let stored = state.stored().await?;
        assert!(stored.pending.is_empty(), "{stored:#?}");
        let owner_epoch = stored
            .owner_epoch
            .clone()
            .ok_or("the speaking launch stored its own epoch")?;
        for pending_id in [&state.overdue, &state.due_later] {
            let timeouts = timeouts_of(&stored.audit, pending_id);
            assert_eq!(
                timeouts.len(),
                1,
                "one timeout of {pending_id}: {:#?}",
                stored.audit
            );
            assert!(
                timeouts
                    .iter()
                    .all(|entry| entry.audit_id.contains(&owner_epoch)),
                "the timeout of {pending_id} was recorded by another launch than the one that \
                 speaks: {timeouts:#?}"
            );
        }
        Ok(())
    }

    /// An observer of gating resolutions that hands each notice it is told
    /// to its row: the request's id and the cause of its end.
    struct Told(tokio::sync::mpsc::UnboundedSender<(String, String)>);

    impl crate::runtime::GatingResolutionObserver for Told {
        fn on_gating_resolution(&self, notice: &crate::runtime::GatingResolutionNotice) {
            let _ = self
                .0
                .send((notice.pending_id.clone(), notice.cause.clone()));
        }
    }

    /// An observer of gating resolutions is told of the timeout a launch
    /// applied as it restored its gating state, although it registers after
    /// the restore. A launch restores that state before any observer
    /// exists, so the notices of the restore are held for the first one.
    /// The launch keeps its gating state across restarts, so the observer is
    /// told as it is told of every end there: by a task of the runtime, once
    /// the state that records the timeout is written. The row waits for
    /// that telling.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_first_gating_observer_is_told_of_the_timeouts_applied_at_restore()
    -> Result<(), Box<dyn std::error::Error>> {
        let profile = GatewayCompatibilityProfile::StdioRpc;
        let directory = tempfile::tempdir()?;
        let state = stored_gating_state(&directory, profile, Duration::from_hours(1)).await?;
        let launch = console_drain_test_composition_over(
            &directory,
            profile,
            None,
            Arc::clone(&state.metadata),
        )
        .await?;
        let (told, mut notices) = tokio::sync::mpsc::unbounded_channel();
        launch
            .runtime()
            .register_gating_resolution_observer(Arc::new(Told(told)))
            .await;
        let first = tokio::time::timeout(Duration::from_mins(1), notices.recv()).await;
        let _ = launch.runtime().shutdown().await;
        let mut heard: Vec<(String, String)> = first.ok().flatten().into_iter().collect();
        while let Ok(more) = notices.try_recv() {
            heard.push(more);
        }
        assert_eq!(
            heard,
            vec![(state.overdue.clone(), "timeout_fallback".to_string())],
            "the observer that registers after the restore is told of the one timeout the \
             restore applied"
        );
        Ok(())
    }

    /// A runtime that keeps its gating state in memory only tells the first
    /// observer of the restore's timeouts inside its registration: there is
    /// no stored state whose write the telling could wait for. A host that
    /// keeps the gating state itself restores it through the runtime's own
    /// door ([`UnifiedRuntime::restore_gating_state`]), as this row does,
    /// into a launch whose metadata store keeps nothing across restarts.
    /// The notice is there when the registration returns: the row asks
    /// nothing of the gating owner in between.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_runtime_that_keeps_no_gating_state_tells_the_first_observer_as_it_registers()
    -> Result<(), Box<dyn std::error::Error>> {
        let profile = GatewayCompatibilityProfile::StdioRpc;
        // What a launch left stored: two approvals, one past its deadline.
        let left = tempfile::tempdir()?;
        let state = stored_gating_state(&left, profile, Duration::from_hours(1)).await?;
        let stored = state.stored().await?;

        let directory = tempfile::tempdir()?;
        let launch = console_drain_test_composition(&directory, profile).await?;
        assert_eq!(
            launch.runtime().gating_retention().await,
            crate::runtime::RecordRetention::Process,
            "the launch keeps its gating state in memory only"
        );
        launch
            .runtime()
            .restore_gating_state(stored)
            .await
            .map_err(|error| format!("the runtime takes the gating state: {error:?}"))?;
        let (told, mut notices) = tokio::sync::mpsc::unbounded_channel();
        launch
            .runtime()
            .register_gating_resolution_observer(Arc::new(Told(told)))
            .await;
        let mut heard = Vec::new();
        while let Ok(notice) = notices.try_recv() {
            heard.push(notice);
        }
        let _ = launch.runtime().shutdown().await;
        assert_eq!(
            heard,
            vec![(state.overdue.clone(), "timeout_fallback".to_string())],
            "the observer is told of the one timeout the restore applied before its \
             registration returns"
        );
        Ok(())
    }

    /// A candidate launch says, in one `candidate launch census` warning,
    /// how many stored approvals are past their deadline as it starts: the
    /// ones whose timeout it leaves to the launch that speaks.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_candidate_launch_counts_the_approvals_it_leaves_past_their_deadline()
    -> Result<(), Box<dyn std::error::Error>> {
        let profile = GatewayCompatibilityProfile::StdioRpc;
        let directory = tempfile::tempdir()?;
        let state = stored_gating_state(&directory, profile, Duration::from_mins(10)).await?;

        let (candidate, log) =
            crate::test_diagnostics::capture_warnings(console_drain_test_composition_as(
                &directory,
                profile,
                None,
                Arc::clone(&state.metadata),
                CompositionAuthority::NonAuthoritative,
            ))
            .await;
        let candidate = candidate?;
        let census: Vec<&str> = log
            .lines()
            .filter(|line| {
                line.contains("candidate launch census") && line.contains("stored gating state")
            })
            .collect();
        assert_eq!(census.len(), 1, "{log}");
        assert!(
            census.iter().all(|line| line.contains("past_deadline=1")),
            "{log}"
        );
        let _ = candidate.runtime().shutdown().await;
        Ok(())
    }

    /// A candidate launch over a durable metadata store reports the
    /// retention of the gating state it shows, which is the stored one:
    /// `durable`, as the launch that speaks reports it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_candidate_launch_reports_the_retention_of_the_gating_state_it_reads()
    -> Result<(), Box<dyn std::error::Error>> {
        let profile = GatewayCompatibilityProfile::StdioRpc;
        let directory = tempfile::tempdir()?;
        let state = stored_gating_state(&directory, profile, Duration::from_mins(10)).await?;
        let candidate = console_drain_test_composition_as(
            &directory,
            profile,
            None,
            Arc::clone(&state.metadata),
            CompositionAuthority::NonAuthoritative,
        )
        .await?;
        assert_eq!(
            gating_audit_retention(candidate.runtime()).await?,
            serde_json::json!("durable")
        );
        let _ = candidate.runtime().shutdown().await;
        Ok(())
    }

    /// Control: a launch that speaks for its composition, over the same
    /// stored state, keeps writing it as before. It applies both timeouts
    /// and the stored state shows them while the launch still runs: neither
    /// approval is pending there, each has its one `timeout_fallback` row,
    /// and the audit reads report `durable` retention.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_launch_that_speaks_writes_the_timeouts_of_the_stored_gating_state()
    -> Result<(), Box<dyn std::error::Error>> {
        let profile = GatewayCompatibilityProfile::StdioRpc;
        let directory = tempfile::tempdir()?;
        let state = stored_gating_state(&directory, profile, Duration::from_millis(500)).await?;
        let before = every_table_of(&state.path)?;

        let next = console_drain_test_composition_over(
            &directory,
            profile,
            None,
            Arc::clone(&state.metadata),
        )
        .await?;
        wait_past(state.due_later_at_ms).await;
        read_the_gating_state(next.runtime()).await?;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut written = false;
        while tokio::time::Instant::now() < deadline {
            let stored = state.stored().await?;
            if stored.pending.is_empty()
                && [&state.overdue, &state.due_later]
                    .iter()
                    .all(|pending_id| timeouts_of(&stored.audit, pending_id).len() == 1)
            {
                written = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(
            written,
            "both timeouts were written before any shutdown: {:#?}",
            state.stored().await?
        );
        assert_ne!(
            every_table_of(&state.path)?,
            before,
            "the metadata store holds the timeouts"
        );
        assert_eq!(
            gating_audit_retention(next.runtime()).await?,
            serde_json::json!("durable")
        );
        let _ = next.runtime().shutdown().await;
        Ok(())
    }

    fn console_drain_event(
        event_id: &str,
        event_type: &str,
        payload: serde_json::Value,
    ) -> EventEnvelope<UnifiedEvent> {
        EventEnvelope {
            event_id: event_id.to_string(),
            source: "gateway-console-drain".to_string(),
            timestamp_ms: 1,
            event: UnifiedEvent::Agent {
                agent_id: "rt:worker:1".to_string(),
                event_type: event_type.to_string(),
                payload: Some(payload),
            },
        }
    }

    async fn wait_for_console_drain_event(
        store: &crate::unified_runtime::ConsoleEventStore,
        event_id: &str,
        phase: Option<&str>,
    ) -> Result<
        Vec<crate::console_contracts::ConsoleIdentityEventEnvelope>,
        Box<dyn std::error::Error>,
    > {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let replay = store
                    .replay_all(None)
                    .await
                    .map_err(|error| format!("console replay failed: {error:?}"))?;
                if replay.iter().any(|event| event.event_id == event_id)
                    && store.response_phase_for_identity("worker").await.as_deref() == phase
                {
                    return Ok(replay);
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?
    }

    /// Both shipped hosts serve their own axum router. Activation must own
    /// the runtime ingress drain or history can look complete while the
    /// console reservation remains waiting and prevents the next send.
    #[tokio::test]
    async fn gateway_activation_drains_console_events_for_both_profiles()
    -> Result<(), Box<dyn std::error::Error>> {
        use serde_json::json;

        for (profile, include_interaction) in [
            (GatewayCompatibilityProfile::ConsoleHttp, true),
            (GatewayCompatibilityProfile::ConsoleHttp, false),
            (GatewayCompatibilityProfile::StdioRpc, true),
            (GatewayCompatibilityProfile::StdioRpc, false),
        ] {
            let directory = tempfile::tempdir()?;
            let composition = console_drain_test_composition(&directory, profile).await?;
            let ingress = composition
                .runtime()
                .install_test_console_event_ingress()
                .await;
            let store = composition.runtime().console_events();
            let interaction = uuid::Uuid::from_u128(41).to_string();
            let expected_interaction = include_interaction.then_some(interaction.as_str());
            let run_id = uuid::Uuid::from_u128(42).to_string();
            let lineage = json!({
                "interaction_id": expected_interaction,
                "run_id": run_id,
            });
            // A run-only terminal clears its current run phase without
            // borrowing or claiming to consume this console reservation.
            composition
                .runtime()
                .reserve_identity_interaction(
                    "worker",
                    Some("rt:worker:1"),
                    &interaction,
                    "console",
                    json!("hello"),
                )
                .await?;
            assert_eq!(
                store.response_phase_for_identity("worker").await.as_deref(),
                Some("waiting"),
                "{profile:?} must establish the pending reservation"
            );

            // Queue a real forwarded envelope before activation. No helper
            // below calls drain_mob_agent_events or projects into the store.
            ingress
                .send(console_drain_event(
                    "gateway-run-start",
                    "run_started",
                    json!({
                        "identity": lineage,
                        "session_id": uuid::Uuid::from_u128(43).to_string(),
                        "input": { "kind": "content", "content": "hello" },
                    }),
                ))
                .await?;
            let composition = composition.activate();
            wait_for_console_drain_event(&store, "gateway-run-start", Some("waiting")).await?;

            ingress
                .send(console_drain_event(
                    "gateway-delta",
                    "text_delta",
                    json!({ "identity": lineage, "delta": "working" }),
                ))
                .await?;
            wait_for_console_drain_event(&store, "gateway-delta", Some("generating")).await?;
            ingress
                .send(console_drain_event(
                    "gateway-run-end",
                    "run_completed",
                    json!({ "identity": lineage, "result": "done" }),
                ))
                .await?;
            let replay = wait_for_console_drain_event(&store, "gateway-run-end", None).await?;
            let projected: Vec<_> = replay
                .iter()
                .filter(|event| event.identity == "worker")
                .collect();
            assert_eq!(
                projected
                    .iter()
                    .map(|event| event.event_type.as_str())
                    .collect::<Vec<_>>(),
                ["run_started", "text_delta", "interaction_complete"],
                "{profile:?} must retain ordered live replay"
            );
            assert!(
                projected.iter().all(|event| {
                    event.interaction_id.as_deref() == expected_interaction
                        && event.data["identity"]["interaction_id"].as_str() == expected_interaction
                        && event.data["identity"]["run_id"].as_str() == Some(run_id.as_str())
                        && event.data["run_id"].as_str() == Some(run_id.as_str())
                }),
                "{profile:?} include_interaction={include_interaction} must retain exact run attribution"
            );

            let drain_abort = composition
                .state
                .event_drain_task
                .lock()
                .await
                .as_ref()
                .ok_or("activated gateway has no event drain")?
                .abort_handle();
            assert!(!drain_abort.is_finished());
            let server = GatewayHttpBinding::bind_loopback()
                .await?
                .serve(Router::new());
            let shutdown = composition
                .shutdown(
                    server,
                    || async {
                        assert!(composition.state.event_drain_task.lock().await.is_some());
                        assert!(!drain_abort.is_finished());
                    },
                    || async {
                        assert!(composition.state.event_drain_task.lock().await.is_none());
                        assert!(drain_abort.is_finished());
                    },
                )
                .await;
            assert!(matches!(
                shutdown.http,
                GatewayHttpDrainOutcome::Completed(Ok(()))
            ));
            assert!(
                shutdown
                    .runtime
                    .report
                    .is_some_and(|report| report.cleanup_completed())
            );
            assert_eq!(
                shutdown.runtime.member_mcp_at_exit,
                crate::MemberMcpSettlement::NothingOwned
            );
            assert!(
                drain_abort.is_finished(),
                "{profile:?} must join the drain at shutdown"
            );
            assert!(composition.state.event_drain_task.lock().await.is_none());
        }
        Ok(())
    }

    /// An open Console with no auth requirement, as a local gateway serves
    /// it.
    fn open_console_decisions() -> crate::runtime::RuntimeDecisionState {
        crate::runtime::RuntimeDecisionState {
            bigquery: crate::decisions::BigQueryNaming {
                dataset: "gateway_stream_dataset".to_string(),
                table: "gateway_stream_table".to_string(),
            },
            modules: vec![],
            auth: crate::decisions::AuthPolicy::default(),
            trusted_oidc: crate::runtime::TrustedOidcRuntimeConfig {
                discovery_json: r#"{"issuer":"https://noop.example.com"}"#.to_string(),
                jwks_json: r#"{"keys":[]}"#.to_string(),
                audience: "gateway-stream-tests".to_string(),
                require_verified_email: false,
                shared_account_tokens: false,
            },
            console: crate::decisions::ConsolePolicy {
                require_app_auth: false,
                ..crate::decisions::ConsolePolicy::default()
            },
            ops: crate::decisions::RuntimeOpsPolicy::default(),
            release_metadata: crate::decisions::ReleaseMetadata {
                targets: vec!["crates.io".to_string()],
                support_matrix: "lts".to_string(),
            },
        }
    }

    /// A Console attached to the gateway's event streams when it shuts down
    /// does not hold the shutdown up. The timeline and gating streams end as
    /// the shutdown begins, so the HTTP drain joins them well within its
    /// bound and the shutdown attests complete cleanup; a client that
    /// reconnects finds the listener closed. Such streams otherwise end only
    /// on an auth lapse, a closed channel or a client disconnect, so the
    /// drain ran out its bound and the gateway reported incomplete cleanup.
    #[tokio::test]
    async fn gateway_shutdown_ends_attached_console_streams_within_the_drain_bound()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let composition =
            console_drain_test_composition(&directory, GatewayCompatibilityProfile::ConsoleHttp)
                .await?;
        let app = composition
            .runtime()
            .build_reference_app_router(open_console_decisions());
        let composition = composition.activate();
        let binding = GatewayHttpBinding::bind_loopback().await?;
        let base = binding.http_base_url();
        let server = binding.serve(app);

        let client = reqwest::Client::new();
        let mut streams = Vec::new();
        for path in ["/console/timeline/stream", "/console/gating/stream"] {
            let mut stream = client.get(format!("{base}{path}")).send().await?;
            assert!(stream.status().is_success(), "{path}: {}", stream.status());
            let first = tokio::time::timeout(Duration::from_secs(10), stream.chunk()).await??;
            assert!(
                first.is_some(),
                "{path} is open and has served its first frame"
            );
            streams.push((path, stream));
        }

        let started = tokio::time::Instant::now();
        let shutdown = composition.shutdown(server, || async {}, || async {}).await;
        let elapsed = started.elapsed();
        assert!(
            matches!(shutdown.http, GatewayHttpDrainOutcome::Completed(Ok(()))),
            "the HTTP drain joins the attached streams: {:?} after {elapsed:?}",
            shutdown.http
        );
        assert!(
            elapsed < GATEWAY_HTTP_DRAIN_TIMEOUT,
            "the drain ended within its bound: {elapsed:?}"
        );
        assert!(
            shutdown
                .runtime
                .report
                .is_some_and(|report| report.cleanup_completed()),
            "the shutdown attests complete cleanup"
        );
        for (path, mut stream) in streams {
            let ended = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    match stream.chunk().await {
                        Ok(Some(_)) => {}
                        Ok(None) | Err(_) => return,
                    }
                }
            })
            .await;
            assert!(ended.is_ok(), "{path} ended with the shutdown");
        }
        assert!(
            client
                .get(format!("{base}/console/timeline/stream"))
                .send()
                .await
                .is_err(),
            "a reconnecting Console finds the listener closed"
        );
        Ok(())
    }

    /// Reads `stream` until it ends (a transport error ends it too).
    async fn read_to_end(stream: &mut reqwest::Response) {
        while let Ok(Some(_)) = stream.chunk().await {}
    }

    /// A client attached to an SDK event stream does not hold the shutdown up
    /// either. The agent, mob, mob structural and WorkGraph fact streams end
    /// when the shutdown's HTTP drain begins, so the drain joins them within
    /// its bound and the shutdown attests complete cleanup.
    #[tokio::test]
    async fn gateway_shutdown_ends_attached_sdk_streams_within_the_drain_bound()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let store: Arc<dyn meerkat::WorkGraphStore> =
            Arc::new(meerkat::MemoryWorkGraphStore::default());
        let composition = console_drain_test_composition_with(
            &directory,
            GatewayCompatibilityProfile::ConsoleHttp,
            Some(meerkat::WorkGraphService::new(store)),
        )
        .await?;
        let app = composition
            .runtime()
            .build_reference_app_router(open_console_decisions());
        let composition = composition.activate();
        Box::pin(
            composition
                .runtime()
                .mob_handle()
                .spawn_spec(meerkat_mob::SpawnMemberSpec::new(
                    meerkat_mob::ProfileName::from("worker"),
                    meerkat_mob::AgentIdentity::from("worker-1"),
                )),
        )
        .await?;
        let binding = GatewayHttpBinding::bind_loopback().await?;
        let base = binding.http_base_url();
        let server = binding.serve(app);

        let client = reqwest::Client::new();
        let mut streams = Vec::new();
        for path in [
            "/agents/worker-1/events",
            "/mob/events",
            crate::unified_runtime::mob_events::MOB_EVENTS_STREAM_PATH,
            crate::http_sse::WORKGRAPH_FACTS_STREAM_PATH,
        ] {
            let stream = client.get(format!("{base}{path}")).send().await?;
            assert!(stream.status().is_success(), "{path}: {}", stream.status());
            assert_eq!(
                stream
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok()),
                Some("text/event-stream"),
                "{path} is an open event stream"
            );
            streams.push((path, stream));
        }

        let started = tokio::time::Instant::now();
        let shutdown = composition.shutdown(server, || async {}, || async {}).await;
        let elapsed = started.elapsed();
        assert!(
            matches!(shutdown.http, GatewayHttpDrainOutcome::Completed(Ok(()))),
            "the HTTP drain joins the attached streams: {:?} after {elapsed:?}",
            shutdown.http
        );
        assert!(
            elapsed < GATEWAY_HTTP_DRAIN_TIMEOUT,
            "the drain ended within its bound: {elapsed:?}"
        );
        assert!(
            shutdown
                .runtime
                .report
                .is_some_and(|report| report.cleanup_completed()),
            "the shutdown attests complete cleanup"
        );
        for (path, mut stream) in streams {
            let ended =
                tokio::time::timeout(Duration::from_secs(5), read_to_end(&mut stream)).await;
            assert!(ended.is_ok(), "{path} ended with the shutdown");
        }
        Ok(())
    }

    /// An attached Console stays live while the gateway only stops accepting
    /// connections. The stdio gateway's in-flight drain phase stops admission
    /// and then drains the runtime's in-flight turns: a turn's event in that
    /// window still reaches the attached per-identity stream, and the
    /// timeline and gating streams stay open. All three end only when the
    /// shutdown's HTTP drain begins, which joins them within its bound.
    #[tokio::test]
    async fn attached_console_streams_stay_live_through_the_in_flight_drain_and_end_at_shutdown()
    -> Result<(), Box<dyn std::error::Error>> {
        use serde_json::json;

        let directory = tempfile::tempdir()?;
        let composition =
            console_drain_test_composition(&directory, GatewayCompatibilityProfile::ConsoleHttp)
                .await?;
        let ingress = composition
            .runtime()
            .install_test_console_event_ingress()
            .await;
        let interaction = uuid::Uuid::from_u128(51).to_string();
        composition
            .runtime()
            .reserve_identity_interaction(
                "worker",
                Some("rt:worker:1"),
                &interaction,
                "console",
                json!("hello"),
            )
            .await?;
        let app = composition
            .runtime()
            .build_reference_app_router(open_console_decisions());
        let composition = composition.activate();
        let binding = GatewayHttpBinding::bind_loopback().await?;
        let base = binding.http_base_url();
        let server = binding.serve(app);

        let client = reqwest::Client::new();
        let mut streams = Vec::new();
        for path in [
            "/console/identity/worker/stream",
            "/console/timeline/stream",
            "/console/gating/stream",
        ] {
            let mut stream = client.get(format!("{base}{path}")).send().await?;
            assert!(stream.status().is_success(), "{path}: {}", stream.status());
            let first = tokio::time::timeout(Duration::from_secs(10), stream.chunk()).await??;
            assert!(
                first.is_some(),
                "{path} is open and has served its first frame"
            );
            streams.push((path, stream));
        }

        // The in-flight drain phase, in the stdio gateway's order: admission
        // stops, then the runtime drains the turns in flight.
        server.stop_accepting();
        let drained = composition
            .runtime()
            .drain_in_flight_turns(std::time::Instant::now() + Duration::from_secs(5))
            .await;
        assert!(
            matches!(
                drained.outcome,
                crate::unified_runtime::InFlightDrainOutcome::Drained(_)
            ),
            "{:?}",
            drained.outcome
        );
        // A turn's event in the drain window reaches the attached Console.
        ingress
            .send(console_drain_event(
                "gateway-stream-live-in-drain",
                "run_started",
                json!({
                    "identity": {
                        "interaction_id": interaction,
                        "run_id": uuid::Uuid::from_u128(52).to_string(),
                    },
                    "session_id": uuid::Uuid::from_u128(53).to_string(),
                    "input": { "kind": "content", "content": "hello" },
                }),
            ))
            .await?;
        let (identity_path, identity_stream) = &mut streams[0];
        let delivered = tokio::time::timeout(Duration::from_secs(10), async {
            let mut read = String::new();
            loop {
                match identity_stream.chunk().await {
                    Ok(Some(chunk)) => {
                        read.push_str(&String::from_utf8_lossy(&chunk));
                        if read.contains("gateway-stream-live-in-drain") {
                            return Ok(());
                        }
                    }
                    Ok(None) => return Err(format!("it ended first; read: {read}")),
                    Err(error) => return Err(format!("it failed first: {error}; read: {read}")),
                }
            }
        })
        .await;
        assert!(
            matches!(delivered, Ok(Ok(()))),
            "{identity_path} delivers the turn's frame in the drain window: {delivered:?}"
        );
        for (path, stream) in &mut streams[1..] {
            let ended = tokio::time::timeout(Duration::from_millis(200), read_to_end(stream)).await;
            assert!(ended.is_err(), "{path} is still open in the drain window");
        }

        let started = tokio::time::Instant::now();
        let shutdown = composition.shutdown(server, || async {}, || async {}).await;
        let elapsed = started.elapsed();
        assert!(
            matches!(shutdown.http, GatewayHttpDrainOutcome::Completed(Ok(()))),
            "the HTTP drain joins the attached streams: {:?} after {elapsed:?}",
            shutdown.http
        );
        assert!(
            elapsed < GATEWAY_HTTP_DRAIN_TIMEOUT,
            "the drain ended within its bound: {elapsed:?}"
        );
        assert!(
            shutdown
                .runtime
                .report
                .is_some_and(|report| report.cleanup_completed()),
            "the shutdown attests complete cleanup"
        );
        for (path, mut stream) in streams {
            let ended =
                tokio::time::timeout(Duration::from_secs(5), read_to_end(&mut stream)).await;
            assert!(ended.is_ok(), "{path} ended at the shutdown's HTTP drain");
        }
        Ok(())
    }

    /// The horizon bounds the observation only: an entered shutdown that
    /// outlives it is not cancelled and still runs to its module phase.
    #[tokio::test]
    async fn horizon_cutoff_keeps_the_entered_shutdown_running()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let runtime =
            console_drain_test_composition(&directory, GatewayCompatibilityProfile::StdioRpc)
                .await?
                .into_shared_runtime();
        assert!(runtime.module_is_running().await);
        let shutdown = shutdown_gateway_runtime_within(Arc::clone(&runtime), Duration::ZERO).await;
        assert!(
            shutdown.report.is_none(),
            "a cut-off observation attests nothing"
        );
        tokio::time::timeout(Duration::from_secs(30), async {
            while runtime.module_is_running().await {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        Ok(())
    }

    /// The horizon branch of the executor-exit boundary. The observation is
    /// cut off at once, so there is no runtime report, and the gateway's
    /// executor-exit settlement still joins the member's stdio close through
    /// its whole native attempt (the server ignores EOF and SIGTERM) before
    /// it returns, reporting the native outcome with the server reaped.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn horizon_cutoff_still_settles_member_mcp_at_the_exit_boundary() {
        use crate::test_mcp_fixture::{
            FixtureMode, McpFixture, ProcessState, process_state, runtime_with_member_server,
        };

        let fixture = McpFixture::new();
        let custody = crate::MemberMcpCustody::new();
        let (runtime, pid) =
            runtime_with_member_server(&fixture, FixtureMode::Stubborn, &custody).await;
        let shutdown = shutdown_gateway_runtime_within(Arc::new(runtime), Duration::ZERO).await;
        assert!(
            shutdown.report.is_none(),
            "a cut-off observation attests nothing"
        );
        assert!(
            matches!(
                shutdown.member_mcp_at_exit,
                crate::MemberMcpSettlement::Settled { servers: 1, .. }
            ),
            "{:?}",
            shutdown.member_mcp_at_exit
        );
        assert_eq!(process_state(pid), ProcessState::Gone);
    }

    /// The deadline branch of the executor-exit boundary: every observation
    /// expires while the member's close is still in its native attempt (the
    /// server ignores EOF and SIGTERM, so the close needs its graces). The
    /// boundary reports the expired observation as `deadline`, and still
    /// returns only after that close returned its native outcome: the
    /// executor destroyed after it owns no pending close.
    #[cfg(target_os = "linux")]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_exit_boundary_joins_a_close_its_observation_deadline_missed() {
        use crate::test_mcp_fixture::{
            FixtureMode, McpFixture, ProcessState, process_state, runtime_with_member_server,
        };

        let fixture = McpFixture::new();
        let custody = crate::MemberMcpCustody::new();
        let (runtime, pid) =
            runtime_with_member_server(&fixture, FixtureMode::Stubborn, &custody).await;
        custody.expire_observations_for_test();
        let shutdown = shutdown_gateway_runtime_within(Arc::new(runtime), Duration::ZERO).await;
        assert_eq!(
            shutdown.member_mcp_at_exit,
            crate::MemberMcpSettlement::Unsettled(crate::MemberMcpUnsettled {
                routers: 1,
                servers: 1,
                deadline: 1,
                ..crate::MemberMcpUnsettled::default()
            }),
            "the close's native outcome was joined, and its router counts under deadline"
        );
        assert_eq!(
            process_state(pid),
            ProcessState::Gone,
            "the boundary returned before the native close did"
        );
    }

    #[tokio::test]
    async fn dropping_active_gateway_cancels_its_event_drain()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let composition =
            console_drain_test_composition(&directory, GatewayCompatibilityProfile::ConsoleHttp)
                .await?
                .activate();
        let runtime = Arc::clone(composition.runtime());
        let drain_abort = composition
            .state
            .event_drain_task
            .lock()
            .await
            .as_ref()
            .ok_or("activated gateway has no event drain")?
            .abort_handle();
        assert!(!drain_abort.is_finished());
        drop(composition);
        tokio::time::timeout(Duration::from_secs(3), async {
            while !drain_abort.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await?;
        assert!(runtime.shutdown().await.cleanup_completed());
        Ok(())
    }

    #[test]
    fn compatibility_profiles_pin_the_two_existing_command_surfaces() {
        assert_eq!(
            GatewayCompatibilityProfile::ConsoleHttp.contract(),
            GatewayCompatibilityContract {
                top_level_permissive_init: true,
                registry_resume: true,
                post_init_stdin_rpc: false,
                callback_plane: false,
                single_shot: false,
                maintenance_verbs: true,
            }
        );
        assert_eq!(
            GatewayCompatibilityProfile::StdioRpc.contract(),
            GatewayCompatibilityContract {
                top_level_permissive_init: false,
                registry_resume: false,
                post_init_stdin_rpc: true,
                callback_plane: true,
                single_shot: true,
                maintenance_verbs: false,
            }
        );
    }

    const HOST_CONFIG_FIXTURE: &str = r#"
[self_hosted]
default_model = "gemma-4-31b"

[self_hosted.servers.local]
transport = "openai_compatible"
base_url = "http://127.0.0.1:11434"
api_style = "chat_completions"

[self_hosted.models.gemma-4-31b]
server = "local"
remote_model = "gemma4:31b"

[models.house-model]
provider = "openai"

[realm.global]
default_binding = "local"
"#;

    /// The host config's `[self_hosted]`, `[models]` and `[realm]` tables must
    /// arrive in the loaded `Config`: nothing else in either gateway can
    /// supply them (`TomlDefinition` drops the first and last, and the
    /// registry refuses `[models.<id>] provider = "self_hosted"`).
    #[test]
    fn host_config_carries_self_hosted_models_and_realm_tables()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");
        std::fs::write(&path, HOST_CONFIG_FIXTURE)?;

        let config = load_gateway_host_config(&path)?;

        assert_eq!(
            config
                .self_hosted
                .models
                .get("gemma-4-31b")
                .map(|model| model.server.as_str()),
            Some("local")
        );
        assert!(config.self_hosted.servers.contains_key("local"));
        assert_eq!(
            config.self_hosted.default_model.as_deref(),
            Some("gemma-4-31b")
        );
        assert_eq!(
            config
                .models
                .custom
                .get("house-model")
                .map(|model| model.provider == meerkat_core::Provider::OpenAI),
            Some(true)
        );
        assert!(config.realm.contains_key("global"));
        Ok(())
    }

    #[test]
    fn host_model_fallback_defaults_off_and_preserves_explicit_policy()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("config.toml");
        for enabled in [false, true] {
            std::fs::write(
                &path,
                format!(
                    "[model_fallback]\nenabled = {enabled}\n\
                     chain = [{{ model = \"gpt-5.5\", provider = \"openai\" }}]\n\
                     [model_fallback.policy]\ntrigger_after_attempts = 5\n"
                ),
            )?;
            let config = load_gateway_host_config(&path)?;
            assert_eq!(config.model_fallback.enabled, Some(enabled));
            assert_eq!(config.model_fallback.chain.len(), 1);
            assert_eq!(config.model_fallback.policy.trigger_after_attempts, 5);
            assert!(!config.model_fallback.policy.cross_provider);
        }
        std::fs::write(&path, "")?;
        assert!(!load_gateway_host_config(&path)?.model_fallback.is_enabled());
        Ok(())
    }

    /// meerkat 0.8.43 loads the two persisted pre-0.8.37 `[model_fallback]`
    /// shapes as no fallback policy (with a typed warning) instead of
    /// refusing them: the gateway starts, with fallback off.
    #[test]
    fn host_model_fallback_legacy_shapes_load_with_fallback_off()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("fallback.toml");
        for declaration in [
            "[model_fallback]\nenabled = true\n",
            "[model_fallback]\nuse_catalog_default_chain = true\n",
        ] {
            std::fs::write(&path, declaration)?;
            assert!(
                !load_gateway_host_config(&path)?.model_fallback.is_enabled(),
                "{declaration}"
            );
        }
        Ok(())
    }

    #[test]
    fn host_model_fallback_invalid_policy_is_an_explicit_init_error()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("fallback.toml");
        for declaration in [
            "[model_fallback]\nenabeld = false\n",
            "[model_fallback.policy]\ncross_providre = true\n",
            "[model_fallback.policy]\ntrigger_after_attempts = 0\n",
            "[model_fallback.policy]\nmin_context_headroom = 1.0\n",
            "[[model_fallback.chain]]\nmodel = \"gpt-5.5\"\nunknown = true\n",
        ] {
            std::fs::write(&path, declaration)?;
            let error = load_gateway_host_config(&path)
                .err()
                .ok_or("invalid fallback unexpectedly accepted")?;
            assert!(error.to_string().contains("fallback.toml"), "{error}");
        }
        Ok(())
    }

    /// A named file that cannot be read or parsed is a typed refusal that
    /// names the path, never a silent `Config::default()`.
    #[test]
    fn host_config_refuses_missing_and_malformed_files_by_path()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let missing = dir.path().join("absent.toml");
        let error = load_gateway_host_config(&missing).err();
        assert!(
            matches!(&error, Some(GatewayHostConfigError::Read { path, .. }) if path == &missing),
            "{error:?}"
        );
        assert!(
            error
                .map(|error| error.to_string())
                .unwrap_or_default()
                .contains("absent.toml")
        );

        let malformed = dir.path().join("broken.toml");
        std::fs::write(&malformed, "[self_hosted\n")?;
        let error = load_gateway_host_config(&malformed).err();
        assert!(
            matches!(&error, Some(GatewayHostConfigError::Parse { path, .. }) if path == &malformed),
            "{error:?}"
        );
        Ok(())
    }

    /// A file that parses but fails meerkat's own `Config::validate` is refused
    /// at load by path, with meerkat's message: here a `[self_hosted.models]`
    /// alias whose server is not declared, the fail-late class the ingress
    /// exists to remove (the member would otherwise die at its first build).
    #[test]
    fn host_config_refuses_a_file_that_does_not_validate_by_path()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let dangling = dir.path().join("dangling.toml");
        std::fs::write(
            &dangling,
            "[self_hosted.models.gemma-4-31b]\nserver = \"nowhere\"\nremote_model = \"gemma4:31b\"\n",
        )?;
        let error = load_gateway_host_config(&dangling).err();
        assert!(
            matches!(&error, Some(GatewayHostConfigError::Invalid { path, .. }) if path == &dangling),
            "{error:?}"
        );
        let message = error.map(|error| error.to_string()).unwrap_or_default();
        assert!(message.contains("dangling.toml"), "{message}");
        assert!(message.contains("references unknown server"), "{message}");
        assert!(message.contains("nowhere"), "{message}");
        Ok(())
    }

    /// `TomlDefinition` has no `deny_unknown_fields`, so the two host-config
    /// tables vanish from a parsed definition without a diagnostic. The raw
    /// check must name the table and the option that carries the host config,
    /// and must leave every table that DOES belong in mob.toml alone.
    #[test]
    fn mob_toml_host_config_tables_are_refused_by_name() {
        let self_hosted = "[mob]\nid = \"m\"\n\n[self_hosted.servers.local]\n\
                           base_url = \"http://127.0.0.1:11434\"\n";
        assert_eq!(
            refuse_host_config_tables_in_mob_toml(self_hosted),
            Err(HostConfigTableInMobToml::SelfHosted)
        );
        let realm = "[mob]\nid = \"m\"\n\n[realm.global]\ndefault_binding = \"local\"\n";
        assert_eq!(
            refuse_host_config_tables_in_mob_toml(realm),
            Err(HostConfigTableInMobToml::Realm)
        );
        for table in HostConfigTableInMobToml::ALL {
            let message = table.to_string();
            assert!(
                message.contains(&format!("[{}]", table.table())),
                "{message}"
            );
            assert!(message.contains("meerkat_config_path"), "{message}");
        }
        let ordinary = "[mob]\nid = \"m\"\n\n[profiles.w]\nmodel = \"house-model\"\n\n\
                        [models.house-model]\nprovider = \"openai\"\n";
        assert_eq!(refuse_host_config_tables_in_mob_toml(ordinary), Ok(()));
        // Invalid TOML is the definition parser's verdict, not this check's.
        assert_eq!(refuse_host_config_tables_in_mob_toml("[mob\n"), Ok(()));
    }

    #[tokio::test]
    async fn shutdown_tail_orders_profile_quiesce_runtime_cleanup_then_registry_cleanup() {
        let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let before_observed = Arc::clone(&observed);
        let runtime_observed = Arc::clone(&observed);
        let cleanup_observed = Arc::clone(&observed);

        let (runtime, cleanup) = ordered_shutdown_tail(
            move || async move {
                before_observed
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push("profile_quiesce");
            },
            async move {
                runtime_observed
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push("runtime_shutdown");
                "runtime_report"
            },
            move || async move {
                cleanup_observed
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push("registry_cleanup");
                "cleanup_report"
            },
        )
        .await;

        assert_eq!(runtime, "runtime_report");
        assert_eq!(cleanup, "cleanup_report");
        assert_eq!(
            *observed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            ["profile_quiesce", "runtime_shutdown", "registry_cleanup"]
        );
    }

    #[test]
    fn the_gateway_runtime_starts_the_resolved_worker_count() -> std::io::Result<()> {
        let runtime = gateway_tokio_runtime_with(std::num::NonZeroUsize::new(3))?;
        assert_eq!(runtime.metrics().num_workers(), 3);
        let single = gateway_tokio_runtime_with(std::num::NonZeroUsize::new(1))?;
        assert_eq!(single.metrics().num_workers(), 1);
        Ok(())
    }

    /// A gateway task that waits for an operations registry's durable write
    /// hands its worker back for the wait: the gateway's runtime threads
    /// carry meerkat's thread mark. The runtime here has one worker, and the
    /// store's answer to the write comes from a task of that runtime; a wait
    /// that kept the worker would never be answered.
    #[test]
    fn a_durable_registry_write_waited_for_on_a_gateway_worker_hands_the_worker_back()
    -> Result<(), Box<dyn std::error::Error>> {
        use meerkat_core::ops_lifecycle::{
            OperationId, OperationKind, OperationResult, OperationSpec, OpsLifecycleRegistry,
        };

        let runtime = gateway_tokio_runtime_with(std::num::NonZeroUsize::new(1))?;
        let registry = std::sync::Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());
        let (persist_tx, mut persist_rx) = tokio::sync::mpsc::unbounded_channel::<
            meerkat_runtime::OpsLifecyclePersistenceRequest,
        >();
        registry.set_persistence_channel(
            persist_tx,
            meerkat_core::RuntimeEpochId::new(),
            std::sync::Arc::new(meerkat_core::EpochCursorState::new()),
        );
        // The registry's persistence worker, on a thread of its own as in
        // production. It answers a snapshot once the row's store answers.
        let (answer, answered) = std::sync::mpsc::channel::<()>();
        std::thread::spawn(move || {
            while let Some(request) = persist_rx.blocking_recv() {
                // An answer, or the row's end: the snapshot is written.
                let _ = answered.recv();
                request.complete(Ok(()));
            }
        });
        let spec = OperationSpec {
            id: OperationId::new(),
            kind: OperationKind::BackgroundToolOp,
            owner_session_id: meerkat_core::types::SessionId::new(),
            display_name: "ends-on-a-gateway-worker".into(),
            source_label: "test".into(),
            operation_source: None,
            child_session_id: None,
            expect_peer_channel: false,
        };
        let op_id = spec.id.clone();
        registry.register_operation(spec)?;
        registry.provisioning_succeeded(&op_id)?;

        let (ended_tx, ended_rx) = std::sync::mpsc::channel();
        runtime.spawn({
            let registry = std::sync::Arc::clone(&registry);
            async move {
                // The store's answer. This task runs only once the task
                // below has let the runtime's one worker go.
                drop(tokio::spawn(async move {
                    let _ = answer.send(());
                }));
                let ended = registry.complete_operation(
                    &op_id,
                    OperationResult {
                        id: op_id.clone(),
                        content: "done".into(),
                        is_error: false,
                        duration_ms: 1,
                        tokens_used: 0,
                    },
                );
                let _ = ended_tx.send(ended);
            }
        });
        let ended = ended_rx.recv_timeout(std::time::Duration::from_secs(5));
        // A worker still held by the wait would hold a plain drop for good.
        runtime.shutdown_background();
        assert!(
            matches!(ended, Ok(Ok(()))),
            "a durable registry write waited for on a gateway worker must not keep that worker: {ended:?}"
        );
        Ok(())
    }

    /// Golden envelope for the shared filter builder: the exact strings of
    /// the two binaries, which carried them as their own constants before
    /// this module existed. This is a byte-level pin, not a behavioural one -
    /// each binary keeps its own `EnvFilter`-level test proving its target
    /// actually passes at INFO while dependencies stay at WARN.
    #[test]
    fn default_tracing_filter_reproduces_both_binary_constants() {
        assert_eq!(
            default_tracing_filter("rpc_gateway"),
            "warn,meerkat_meta=info,rpc_gateway=info,meerkat_runtime::idle_memory_return=info"
        );
        assert_eq!(
            default_tracing_filter("meta_gateway"),
            "warn,meerkat_meta=info,meta_gateway=info,meerkat_runtime::idle_memory_return=info"
        );
    }

    /// An operator who turned the idle memory return on reads its lines with
    /// the default filter: the line that says it is on, and each return it
    /// reports at INFO. Its DEBUG lines (the small returns) stay out, and
    /// nothing else of that crate is let through below WARN.
    #[test]
    #[allow(clippy::expect_used)]
    fn default_tracing_filter_shows_the_idle_memory_returns_own_lines() {
        use tracing_subscriber::layer::SubscriberExt;
        for target in ["rpc_gateway", "meta_gateway"] {
            let filter = tracing_subscriber::EnvFilter::try_new(default_tracing_filter(target))
                .expect("default filter must parse");
            let subscriber = tracing_subscriber::registry().with(filter);
            // A second registered Dispatch keeps callsite interest from being
            // cached `never` by threads without a subscriber.
            let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
            tracing::subscriber::with_default(subscriber, || {
                assert!(
                    tracing::enabled!(
                        target: "meerkat_runtime::idle_memory_return",
                        tracing::Level::INFO
                    ),
                    "the idle memory return's INFO lines must pass the default filter of {target}"
                );
                assert!(
                    !tracing::enabled!(
                        target: "meerkat_runtime::idle_memory_return",
                        tracing::Level::DEBUG
                    ),
                    "its DEBUG lines stay filtered for {target}"
                );
                assert!(
                    !tracing::enabled!(
                        target: "meerkat_runtime::ops_lifecycle",
                        tracing::Level::INFO
                    ),
                    "the rest of that crate stays at WARN for {target}"
                );
                assert!(
                    tracing::enabled!(
                        target: "meerkat_runtime::ops_lifecycle",
                        tracing::Level::WARN
                    ),
                    "dependency warnings still pass for {target}"
                );
            });
        }
    }

    /// The filter must keep the crate's own target at INFO for every binary:
    /// dropping `meerkat_meta=info` is the regression that made a working
    /// migration look like a hang, and it would not be visible in a test
    /// that only checked the binary's own target.
    #[test]
    fn default_tracing_filter_always_keeps_the_crate_at_info() {
        for target in ["rpc_gateway", "meta_gateway", "some_future_gateway"] {
            let filter = default_tracing_filter(target);
            assert!(
                filter.contains("meerkat_meta=info"),
                "filter for {target} dropped the crate's own INFO target: {filter}"
            );
            assert!(
                filter.starts_with("warn,"),
                "filter for {target} lost the dependency WARN default: {filter}"
            );
        }
    }

    /// Captures everything a `tracing_subscriber::fmt` subscriber writes so a
    /// test can assert on the rendered line.
    #[derive(Clone, Default)]
    struct CaptureWriter(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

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

    /// What a gateway's closing line may say of its runtime: "complete" only
    /// on a report that attests the cleanup. A report whose cleanup did not
    /// complete names the phases that did not, and no report attests
    /// nothing.
    #[tokio::test]
    async fn the_gateway_closing_says_complete_only_on_a_report_that_attests_it()
    -> Result<(), Box<dyn std::error::Error>> {
        let runtime = crate::unified_runtime::lifecycle::stop_degrade_tests::empty_runtime(
            "gateway-closing-line",
        )
        .await;
        let report = runtime.shutdown().await;
        assert!(report.cleanup_completed());
        assert!(report.phases_not_completed().is_empty());
        let mut observed = GatewayRuntimeShutdown {
            report: Some(report),
            member_mcp_at_exit: crate::MemberMcpSettlement::NothingOwned,
        };
        assert_eq!(observed.closing(), GatewayRuntimeClosing::CleanupCompleted);

        // A stop that failed and a drain that timed out: the phases are
        // named, in the order the shutdown runs them.
        let report = observed.report.as_mut().ok_or("the report")?;
        report.mob_stop = Err(crate::mob_handle_runtime::MobRuntimeError::InvalidInput(
            "a stand-in for a stop that failed",
        ));
        report.drain.timed_out = true;
        assert!(!report.cleanup_completed());
        assert_eq!(
            observed.closing(),
            GatewayRuntimeClosing::CleanupNotCompleted {
                not_completed: vec!["event_drain", "mob_stop"],
            }
        );

        // One phase alone is enough.
        let report = observed.report.as_mut().ok_or("the report")?;
        report.drain.timed_out = false;
        assert_eq!(
            observed.closing(),
            GatewayRuntimeClosing::CleanupNotCompleted {
                not_completed: vec!["mob_stop"],
            }
        );

        // No report: the horizon cut the observation off, or the task failed.
        observed.report = None;
        assert_eq!(observed.closing(), GatewayRuntimeClosing::ReportAbsent);
        Ok(())
    }

    /// Where the one phase short of its boundary is the stand-down of
    /// durable child mobs, held until the process exits, the closing line
    /// may say exactly that: it is neither "complete" nor a cleanup that did
    /// not complete. With one more phase short it is the phases, the held
    /// child mobs among them.
    #[tokio::test]
    async fn the_gateway_closing_says_child_mobs_are_held_where_that_is_all_that_is_left()
    -> Result<(), Box<dyn std::error::Error>> {
        let runtime = crate::unified_runtime::lifecycle::stop_degrade_tests::empty_runtime(
            "gateway-closing-line-held",
        )
        .await;
        let mut report = runtime.shutdown().await;
        assert!(report.cleanup_completed());
        report.child_mob_stand_down =
            crate::ChildMobStandDownOutcome::HeldUntilProcessExit { child_mobs: 1 };
        assert!(!report.cleanup_completed());
        assert!(report.cleanup_retained_until_process_exit());
        assert_eq!(report.phases_not_completed(), ["child_mob_stand_down"]);
        let mut observed = GatewayRuntimeShutdown {
            report: Some(report),
            member_mcp_at_exit: crate::MemberMcpSettlement::NothingOwned,
        };
        let closing = observed.closing();
        assert_eq!(
            closing,
            GatewayRuntimeClosing::CleanupRetainedUntilProcessExit
        );
        assert_ne!(closing, GatewayRuntimeClosing::CleanupCompleted);
        assert!(
            !matches!(closing, GatewayRuntimeClosing::CleanupNotCompleted { .. }),
            "{closing:?}"
        );

        // Held child mobs and a drain that timed out: no longer the held
        // child mobs alone.
        let report = observed.report.as_mut().ok_or("the report")?;
        report.drain.timed_out = true;
        assert!(!report.cleanup_retained_until_process_exit());
        assert_eq!(
            observed.closing(),
            GatewayRuntimeClosing::CleanupNotCompleted {
                not_completed: vec!["event_drain", "child_mob_stand_down"],
            }
        );
        Ok(())
    }

    /// The warning a gateway logs for a shutdown whose cleanup is not
    /// attested names what became of the mob's terminal teardown, beside
    /// the stop's result: a skipped teardown is visible in the one line an
    /// operator of a shipped gateway reads.
    #[tokio::test]
    async fn the_unattested_shutdown_warning_names_the_terminal_teardown_outcome()
    -> Result<(), Box<dyn std::error::Error>> {
        let runtime = crate::unified_runtime::lifecycle::stop_degrade_tests::empty_runtime(
            "gateway-warning-terminal-outcome",
        )
        .await;
        // A destroyed mob's actor has exited, so its Stop meets a closed
        // channel and the shutdown skips the teardown. A mob that has
        // completed does not come this way: its shutdown takes it as a mob
        // that needs no stop.
        let actor = runtime.mob_handle().actor_task_watch();
        runtime.mob_handle().destroy().await?;
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            while !actor.has_ended() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await?;
        let report = runtime.shutdown().await;
        assert!(!report.cleanup_completed());
        assert_eq!(
            format!("{:?}", report.mob_terminal_shutdown),
            "SkippedMobStopFailed"
        );

        let writer = CaptureWriter::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(writer.clone())
            .with_ansi(false)
            .finish();
        // A second registered Dispatch keeps callsite interest from being
        // cached `never` by threads without a subscriber.
        let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        let logged = tracing::subscriber::set_default(subscriber);
        let observed = observe_runtime_shutdown(
            tokio::spawn(async move { report }),
            std::time::Duration::from_secs(5),
        )
        .await;
        drop(logged);

        assert!(observed.is_some(), "the report is handed on");
        let log = writer.contents();
        let warning = log
            .lines()
            .find(|line| {
                line.contains("gateway runtime shutdown completed without cleanup attestation")
            })
            .ok_or("the warning of an unattested shutdown was not logged")?;
        assert!(
            warning.contains(" mob_terminal_shutdown=skipped_mob_stop_failed"),
            "{warning}"
        );
        Ok(())
    }

    /// A panic must leave an ERROR line in the tracing stream naming the
    /// thread, the source location and the payload. Without the hook the
    /// only record is the default hook's plain stderr text, which is not in
    /// the log stream at all when stderr is redirected; the tests that
    /// drive the real binaries cannot make a gateway panic on demand, so the
    /// hook is proven here on the test thread with a thread-local subscriber.
    #[test]
    // The panics ARE the subject under test; they are caught two lines later.
    #[allow(clippy::panic)]
    fn panic_hook_reports_thread_location_and_payload_through_tracing() {
        install_gateway_panic_hook();
        let writer = CaptureWriter::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(writer.clone())
            .with_ansi(false)
            .finish();
        let current = std::thread::current();
        let this_thread = current.name().unwrap_or("<unnamed>").to_string();
        // A second registered Dispatch keeps callsite interest from being
        // cached `never` by threads without a subscriber.
        let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        let outcomes = tracing::subscriber::with_default(subscriber, || {
            // A formatted message carries a `String` payload, a literal
            // carries a `&str`; both downcasts must render the text.
            let formatted = std::panic::catch_unwind(|| {
                panic!("gateway panic hook marker {}", 40 + 2);
            });
            let literal = std::panic::catch_unwind(|| {
                panic!("gateway panic hook literal marker");
            });
            (formatted, literal)
        });
        assert!(outcomes.0.is_err() && outcomes.1.is_err());

        let log = writer.contents();
        let error_lines: Vec<&str> = log.lines().filter(|line| line.contains("ERROR")).collect();
        assert!(
            error_lines
                .iter()
                .any(|line| line.contains("gateway panic hook marker 42")),
            "formatted panic payload missing from the tracing stream:\n{log}"
        );
        assert!(
            error_lines
                .iter()
                .any(|line| line.contains("gateway panic hook literal marker")),
            "literal panic payload missing from the tracing stream:\n{log}"
        );
        for line in &error_lines {
            assert!(
                line.contains("gateway_composition.rs"),
                "panic line does not name the source file: {line}"
            );
            assert!(
                line.contains("line=") && line.contains("column="),
                "panic line does not carry the source position: {line}"
            );
            assert!(
                line.contains(&this_thread),
                "panic line does not name the panicking thread {this_thread:?}: {line}"
            );
        }
    }

    #[test]
    fn control_listen_arg_absent_is_none() -> Result<(), String> {
        let args = vec!["--persistent".to_string()];
        assert!(parse_control_listen_arg(&args)?.is_none());
        Ok(())
    }

    #[test]
    fn control_listen_arg_parses_tcp() -> Result<(), String> {
        let args = vec![
            "--persistent".to_string(),
            "--control-listen".to_string(),
            "tcp://127.0.0.1:0".to_string(),
        ];
        assert!(parse_control_listen_arg(&args)?.is_some());
        Ok(())
    }

    /// A trailing `--control-listen` is a launch error, not a silently
    /// ignored flag: both binaries exit 2 on this.
    #[test]
    fn control_listen_arg_without_value_is_an_error() {
        let args = vec!["--control-listen".to_string()];
        let error = parse_control_listen_arg(&args).err().unwrap_or_default();
        assert!(
            error.contains("requires an address"),
            "unexpected error text: {error}"
        );
    }

    /// `inproc` has no listener; the refusal must name the flag so the
    /// operator can tell which argument was rejected.
    #[test]
    fn control_listen_arg_rejects_inproc_and_names_the_flag() {
        let args = vec!["--control-listen".to_string(), "inproc".to_string()];
        let error = parse_control_listen_arg(&args).err().unwrap_or_default();
        assert!(
            error.starts_with("--control-listen: "),
            "refusal must name the flag: {error}"
        );
    }

    // -----------------------------------------------------------------------
    // HTTP listener binding and exposure policy
    // -----------------------------------------------------------------------

    /// A JWKS with one key: what an `auth_config` launch trusts. Any key
    /// shape will do for the gate, which asks only "is there a key".
    const ONE_KEY_JWKS: &str =
        r#"{"keys":[{"kid":"k1","kty":"oct","alg":"HS256","k":"c2VjcmV0LWJ5dGVz"}]}"#;

    fn open_console() -> RuntimeDecisionState {
        RuntimeDecisionState::local_console(
            crate::decisions::ConsolePolicy {
                require_app_auth: false,
                ..crate::decisions::ConsolePolicy::default()
            },
            None,
        )
    }

    fn closed_console_without_keys() -> RuntimeDecisionState {
        RuntimeDecisionState::local_console(crate::decisions::ConsolePolicy::default(), None)
    }

    fn authenticated_console() -> RuntimeDecisionState {
        let mut state = closed_console_without_keys();
        state.trusted_oidc.jwks_json = ONE_KEY_JWKS.to_string();
        state
    }

    #[tokio::test]
    async fn streaming_listener_disables_nagle() -> std::io::Result<()> {
        use axum::serve::Listener;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let mut listener = super::streaming_listener(listener);
        let _client = tokio::net::TcpStream::connect(listener.local_addr()?).await?;
        let (socket, _) = listener.accept().await;
        assert!(socket.nodelay()?);
        Ok(())
    }

    /// The default constructor must stay byte-identical to every earlier
    /// release: loopback, ephemeral port, `http://127.0.0.1:<port>`.
    #[tokio::test]
    async fn bind_loopback_reports_the_pre_existing_base_url_form() -> std::io::Result<()> {
        let binding = GatewayHttpBinding::bind_loopback().await?;
        assert_eq!(binding.local_addr().ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(
            binding.http_base_url(),
            format!("http://127.0.0.1:{}", binding.port())
        );
        assert_eq!(binding.advertised_base_url(), None);
        Ok(())
    }

    /// A wildcard bind is reported at the loopback a same-host client can
    /// dial, with the kernel-assigned port, and the advertised base rides
    /// beside it with its trailing slash normalised away.
    #[tokio::test]
    async fn bind_unspecified_reports_a_reachable_loopback_base_url() -> std::io::Result<()> {
        let binding = GatewayHttpBinding::bind("0.0.0.0:0".parse().map_err(std::io::Error::other)?)
            .await?
            .with_advertised_base_url(Some("https://mob.example.com/".to_string()));
        assert!(binding.local_addr().ip().is_unspecified());
        assert_ne!(binding.port(), 0);
        assert_eq!(
            binding.http_base_url(),
            format!("http://127.0.0.1:{}", binding.port())
        );
        assert_eq!(
            binding.reachable_addr(),
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), binding.port())
        );
        assert_eq!(
            binding.advertised_base_url(),
            Some("https://mob.example.com")
        );
        Ok(())
    }

    /// The loopback mapping is a pure function of the bound address: both
    /// wildcard families map to their loopback, every concrete address is
    /// left alone (a listener on one interface does not answer on loopback).
    #[test]
    fn loopback_reachable_addr_maps_wildcards_only() -> Result<(), std::net::AddrParseError> {
        assert_eq!(
            loopback_reachable_addr("0.0.0.0:8080".parse()?),
            "127.0.0.1:8080".parse()?
        );
        assert_eq!(
            loopback_reachable_addr("[::]:8080".parse()?),
            "[::1]:8080".parse()?
        );
        assert_eq!(
            loopback_reachable_addr("192.0.2.10:8080".parse()?),
            "192.0.2.10:8080".parse()?
        );
        assert_eq!(
            loopback_reachable_addr("127.0.0.1:41".parse()?),
            "127.0.0.1:41".parse()?
        );
        Ok(())
    }

    /// The gate itself, independent of any decision state: loopback always
    /// passes, non-loopback passes only with the acknowledgement, and the
    /// refusal names the address and every way out.
    #[test]
    fn http_bind_policy_refuses_non_loopback_without_allow_remote()
    -> Result<(), std::net::AddrParseError> {
        for loopback in ["127.0.0.1:0", "[::1]:8080", "127.0.0.2:9"] {
            assert_eq!(
                validate_http_bind_policy(
                    GatewaySurface::MetaGateway,
                    loopback.parse()?,
                    HttpBindPolicy::local_only()
                ),
                Ok(())
            );
        }
        for remote in ["0.0.0.0:8080", "[::]:8080", "192.0.2.10:8080"] {
            let listen: SocketAddr = remote.parse()?;
            let error = validate_http_bind_policy(
                GatewaySurface::RpcGateway,
                listen,
                HttpBindPolicy::local_only(),
            );
            assert_eq!(
                error,
                Err(HttpBindPolicyError::RemoteBindRequiresExplicitAllow {
                    surface: GatewaySurface::RpcGateway,
                    listen,
                })
            );
            let message = error
                .map(|()| String::new())
                .unwrap_or_else(|error| error.to_string());
            assert!(message.contains(remote), "{message}");
            assert!(message.contains("rpc_gateway"), "{message}");
            assert!(message.contains("allow_remote"), "{message}");
            assert!(message.contains("auth_config"), "{message}");
            assert!(message.contains("META_HTTP_ALLOW_REMOTE"), "{message}");
            assert_eq!(
                validate_http_bind_policy(
                    GatewaySurface::MetaGateway,
                    listen,
                    HttpBindPolicy::allow_remote()
                ),
                Ok(())
            );
        }
        Ok(())
    }

    /// The surface enum is what a message names: both binaries spell
    /// themselves the way their `--version` output does.
    #[test]
    fn gateway_surface_display_is_the_binary_name() {
        assert_eq!(GatewaySurface::RpcGateway.to_string(), "rpc_gateway");
        assert_eq!(GatewaySurface::MetaGateway.to_string(), "meta_gateway");
    }

    /// The gateway resolution: enforced console auth opens the gate on its
    /// own; an open console does not; a console that REQUIRES auth but
    /// trusts no key (closed to everyone) does not either, because refusing
    /// everyone is not authenticating anyone; the acknowledgement always does.
    #[test]
    fn http_bind_policy_for_gateway_treats_enforced_console_auth_as_allow() {
        assert_eq!(
            ConsoleAuthPosture::of(&authenticated_console()),
            ConsoleAuthPosture::Enforced
        );
        assert_eq!(
            ConsoleAuthPosture::of(&open_console()),
            ConsoleAuthPosture::Open
        );
        assert_eq!(
            ConsoleAuthPosture::of(&closed_console_without_keys()),
            ConsoleAuthPosture::ClosedToEveryCaller
        );
        assert!(ConsoleAuthPosture::Enforced.is_enforced());
        assert!(!ConsoleAuthPosture::Open.is_enforced());
        assert!(!ConsoleAuthPosture::ClosedToEveryCaller.is_enforced());

        assert_eq!(
            HttpBindPolicy::for_gateway(false, &authenticated_console()),
            HttpBindPolicy::allow_remote()
        );
        assert_eq!(
            HttpBindPolicy::for_gateway(false, &open_console()),
            HttpBindPolicy::local_only()
        );
        assert_eq!(
            HttpBindPolicy::for_gateway(false, &closed_console_without_keys()),
            HttpBindPolicy::local_only()
        );
        assert_eq!(
            HttpBindPolicy::for_gateway(true, &open_console()),
            HttpBindPolicy::allow_remote()
        );
    }

    #[test]
    fn parse_http_listen_addr_accepts_ip_literals_and_refuses_hostnames() {
        assert_eq!(
            parse_http_listen_addr(" 0.0.0.0:8080 ").ok(),
            "0.0.0.0:8080".parse().ok()
        );
        assert_eq!(
            parse_http_listen_addr("[::]:8080").ok(),
            "[::]:8080".parse().ok()
        );
        for bad in ["localhost:8080", "8080", "0.0.0.0", ""] {
            let error = parse_http_listen_addr(bad).err();
            assert!(
                matches!(&error, Some(HttpExposureParseError::ListenAddress { value, .. }) if value == bad),
                "{bad:?}: {error:?}"
            );
            let message = error.map(|error| error.to_string()).unwrap_or_default();
            assert!(message.contains("HOST:PORT"), "{bad:?}: {message}");
        }
    }

    #[test]
    fn parse_http_public_base_url_requires_an_absolute_http_url() {
        assert_eq!(
            parse_http_public_base_url(" https://mob.example.com/ ").as_deref(),
            Ok("https://mob.example.com")
        );
        assert_eq!(
            parse_http_public_base_url("http://192.168.0.10:8080").as_deref(),
            Ok("http://192.168.0.10:8080")
        );
        for bad in ["mob.example.com", "ws://mob.example.com", ""] {
            assert_eq!(
                parse_http_public_base_url(bad),
                Err(HttpExposureParseError::PublicBaseUrlNotAbsoluteHttp {
                    value: bad.to_string()
                }),
                "{bad:?}"
            );
        }
        assert_eq!(
            parse_http_public_base_url("https://"),
            Err(HttpExposureParseError::PublicBaseUrlNoHost {
                value: "https://".to_string()
            })
        );
    }

    /// Without the flag the gateways start as usual; the flag without a
    /// directory (or followed by another flag) is a usage error, exit 2,
    /// that writes nothing.
    #[test]
    fn write_mcp_apps_sandbox_arg_needs_a_directory() {
        let args = |values: &[&str]| values.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            [
                write_mcp_apps_sandbox_arg(&args(&["--persistent"])),
                write_mcp_apps_sandbox_arg(&args(&["--write-mcp-apps-sandbox"])),
                write_mcp_apps_sandbox_arg(&args(&["--write-mcp-apps-sandbox", "--persistent"])),
            ],
            [None, Some(2), Some(2)]
        );
    }

    #[test]
    fn parse_http_listen_arg_mirrors_the_control_listen_flag() -> Result<(), HttpExposureParseError>
    {
        let absent = vec!["--persistent".to_string()];
        assert!(parse_http_listen_arg(&absent)?.is_none());

        let present = vec!["--http-listen".to_string(), "0.0.0.0:8080".to_string()];
        assert_eq!(
            parse_http_listen_arg(&present)?,
            "0.0.0.0:8080".parse().ok()
        );

        let missing_value = vec!["--http-listen".to_string()];
        let error = parse_http_listen_arg(&missing_value).err();
        assert_eq!(error, Some(HttpExposureParseError::ListenFlagMissingValue));
        let message = error.map(|error| error.to_string()).unwrap_or_default();
        assert!(message.contains("--http-listen requires"), "{message}");

        let malformed = vec!["--http-listen".to_string(), "localhost:8080".to_string()];
        let error = parse_http_listen_arg(&malformed).err();
        assert!(
            matches!(&error, Some(HttpExposureParseError::ListenFlagAddress { value, .. }) if value == "localhost:8080"),
            "{error:?}"
        );
        let message = error.map(|error| error.to_string()).unwrap_or_default();
        assert!(message.starts_with("--http-listen:"), "{message}");
        Ok(())
    }

    /// The firing role follows the launch's declared composition authority
    /// and nothing else: only a launch that speaks for the composition (the
    /// default) may drive its schedule store.
    #[test]
    fn only_an_authoritative_launch_executes_schedules() {
        assert_eq!(
            ScheduleFiringRole::for_composition_authority(CompositionAuthority::Authoritative),
            ScheduleFiringRole::Executor
        );
        assert_eq!(
            ScheduleFiringRole::for_composition_authority(CompositionAuthority::NonAuthoritative),
            ScheduleFiringRole::QuiescedCandidate
        );
        assert_eq!(
            ScheduleFiringRole::for_composition_authority(CompositionAuthority::default()),
            ScheduleFiringRole::Executor,
            "a launch that declares nothing keeps executing schedules"
        );
    }

    /// Neither the refusal of a remote bind nor the warning a remote bind
    /// logs sends an operator to an authenticating proxy: the Console reads
    /// identity only from a token it verifies itself, so behind such a proxy
    /// every person is one anonymous caller. Both texts say so.
    #[test]
    fn remote_bind_texts_name_the_anonymous_console() -> Result<(), std::net::AddrParseError> {
        let listen: SocketAddr = "0.0.0.0:8080".parse()?;
        let refusal = HttpBindPolicyError::RemoteBindRequiresExplicitAllow {
            surface: GatewaySurface::MetaGateway,
            listen,
        }
        .to_string();
        let writer = CaptureWriter::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(writer.clone())
            .with_ansi(false)
            .finish();
        // A second registered Dispatch keeps callsite interest from being
        // cached `never` by threads without a subscriber.
        let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        tracing::subscriber::with_default(subscriber, || {
            warn_on_non_loopback_bind(
                GatewaySurface::MetaGateway,
                listen,
                &open_console_decisions(),
            );
        });
        let warning = writer.contents();
        for text in [refusal.as_str(), warning.as_str()] {
            assert!(!text.contains("authenticating proxy"), "{text}");
            assert!(text.contains("anonymous"), "{text}");
        }
        Ok(())
    }

    /// An open Console serves only the hosts it is reached at: a loopback
    /// name, its listen address or its public base URL. A request that names
    /// another host (a page that rebound its own name to this listener) is
    /// refused 403.
    #[tokio::test]
    async fn open_console_refuses_a_foreign_host() -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let composition =
            console_drain_test_composition(&directory, GatewayCompatibilityProfile::ConsoleHttp)
                .await?;
        let app = composition
            .runtime()
            .build_reference_app_router(open_console_decisions());
        let composition = composition.activate();
        let binding = GatewayHttpBinding::bind_loopback()
            .await?
            .with_advertised_base_url(Some("https://mob.example.com".to_string()));
        let base = binding.http_base_url();
        let port = binding.port();
        let server = binding.serve(app);
        let client = reqwest::Client::new();
        let mut answers = Vec::new();
        for host in [
            format!("rebound.example.net:{port}"),
            format!("127.0.0.1:{port}"),
            format!("localhost:{port}"),
            "mob.example.com".to_string(),
        ] {
            let status = client
                .post(format!("{base}/console/rpc"))
                .header(reqwest::header::HOST, host.as_str())
                .json(&serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": crate::rpc::CONSOLE_WHOAMI_METHOD,
                    "params": {},
                }))
                .send()
                .await?
                .status();
            answers.push((host, status.as_u16()));
        }
        // The console's other routes (its page, its event streams) answer
        // only the hosts it serves too; a health probe answers any host.
        let mut other_routes = Vec::new();
        for path in ["/console", "/mob/events", "/healthz"] {
            let status = client
                .get(format!("{base}{path}"))
                .header(
                    reqwest::header::HOST,
                    format!("rebound.example.net:{port}").as_str(),
                )
                .send()
                .await?
                .status();
            other_routes.push((path, status == reqwest::StatusCode::FORBIDDEN));
        }
        // The health summary names members, so it answers only the hosts
        // the console serves.
        let mut summaries = Vec::new();
        for host in [
            format!("rebound.example.net:{port}"),
            format!("127.0.0.1:{port}"),
        ] {
            let status = client
                .get(format!("{base}/healthz"))
                .header(reqwest::header::HOST, host.as_str())
                .header(reqwest::header::ACCEPT, "application/json")
                .send()
                .await?
                .status();
            summaries.push((host, status.as_u16()));
        }
        let _ = composition.shutdown(server, || async {}, || async {}).await;
        assert_eq!(
            answers,
            vec![
                (format!("rebound.example.net:{port}"), 403),
                (format!("127.0.0.1:{port}"), 200),
                (format!("localhost:{port}"), 200),
                ("mob.example.com".to_string(), 200),
            ]
        );
        assert_eq!(
            other_routes,
            vec![
                ("/console", true),
                ("/mob/events", true),
                ("/healthz", false)
            ]
        );
        assert_eq!(
            summaries,
            vec![
                (format!("rebound.example.net:{port}"), 403),
                (format!("127.0.0.1:{port}"), 200),
            ]
        );
        Ok(())
    }

    /// Objects that use a key the JSON layer reserves for itself, as a
    /// request's text can hold them: first with another key, alone, behind
    /// another key, with its first character written as an escape, and under
    /// another name of the namespace inside an array.
    fn objects_with_a_reserved_key() -> Vec<String> {
        // The dollar sign as a `u` escape, built here so that this file
        // holds no such escape itself.
        let escaped_dollar = ["\\", "u", "0024"].concat();
        vec![
            r#"{"$serde_json::private::RawValue":"{}","item":"private-notes"}"#.to_string(),
            r#"{"$serde_json::private::RawValue":"{\"item\":\"private-notes\"}"}"#.to_string(),
            r#"{"item":"private-notes","$serde_json::private::RawValue":"{}"}"#.to_string(),
            format!(
                r#"{{"item":"private-notes","{escaped_dollar}serde_json::private::RawValue":"{{}}"}}"#
            ),
            r#"{"items":[1,{"item":"private-notes","$serde_json::private::Other":"x"}]}"#
                .to_string(),
        ]
    }

    /// Post `body` as JSON to `path`, naming `host` when one is given, and
    /// answer the status and the body's text.
    async fn post_json_text(
        client: &reqwest::Client,
        url: String,
        host: Option<&str>,
        body: String,
    ) -> Result<(u16, String), Box<dyn std::error::Error>> {
        let mut request = client
            .post(url)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body);
        if let Some(host) = host {
            request = request.header(reqwest::header::HOST, host);
        }
        let response = request.send().await?;
        let status = response.status().as_u16();
        Ok((status, response.text().await?))
    }

    /// A refusal names the namespace and holds nothing of the request.
    fn assert_names_the_namespace_only(said: &str, what: &str) {
        assert!(
            said.contains("a key that begins with `$serde_json::private::`"),
            "{what}: {said}"
        );
        assert!(
            !said.contains("private-notes") && !said.contains("RawValue"),
            "{what}: {said}"
        );
    }

    /// A request whose JSON body uses a key that begins with
    /// `$serde_json::private::` is answered 400 where the listener serves,
    /// before any route runs. A body that reads as a JSON-RPC request with
    /// an id is answered as one, under that id; any other body is answered
    /// with the Console's error body. The walk runs in front of the host
    /// check: a request for a host this Console does not serve is still
    /// answered 403 when its body is clean, and 400 when it is not. A body
    /// that only resembles such a key reaches its route, and a body over
    /// the limit is left to its route.
    #[tokio::test]
    async fn the_http_door_refuses_a_json_body_with_a_reserved_key_before_any_route()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let composition =
            console_drain_test_composition(&directory, GatewayCompatibilityProfile::ConsoleHttp)
                .await?;
        let app = composition
            .runtime()
            .build_reference_app_router(open_console_decisions());
        let composition = composition.activate();
        let binding = GatewayHttpBinding::bind_loopback().await?;
        let base = binding.http_base_url();
        let port = binding.port();
        let server = binding.serve(app);
        let client = reqwest::Client::new();
        let rpc = format!("{base}/console/rpc");
        let whoami = crate::rpc::CONSOLE_WHOAMI_METHOD;
        let foreign = format!("rebound.example.net:{port}");
        let objects = objects_with_a_reserved_key();

        // A JSON-RPC request is answered under its own id.
        let mut refused = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            for id in [
                serde_json::json!(index),
                serde_json::json!(format!("req-{index}")),
            ] {
                let body = format!(
                    r#"{{"jsonrpc":"2.0","id":{id},"method":"{whoami}","params":{object}}}"#
                );
                let (status, text) = post_json_text(&client, rpc.clone(), None, body).await?;
                refused.push((id, status, text));
            }
        }

        // The other shapes of a body are answered with the Console's error
        // body: a method without an id that can be read, a notification,
        // and a body that is no JSON-RPC request.
        let object = &objects[2];
        let mut other_shapes = Vec::new();
        for (shape, body) in [
            (
                "a method and an id that cannot be read",
                format!(r#"{{"jsonrpc":"2.0","id":{object},"method":"{whoami}"}}"#),
            ),
            (
                "a notification",
                format!(r#"{{"jsonrpc":"2.0","method":"{whoami}","params":{object}}}"#),
            ),
            ("no JSON-RPC request", format!(r#"{{"note":{object}}}"#)),
        ] {
            let (status, text) = post_json_text(&client, rpc.clone(), None, body).await?;
            other_shapes.push((shape, status, text));
        }

        // The order against the host check.
        let clean = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{whoami}","params":{{}}}}"#);
        let with_key =
            format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{whoami}","params":{object}}}"#);
        let (foreign_clean, _) =
            post_json_text(&client, rpc.clone(), Some(&foreign), clean.clone()).await?;
        let (foreign_with_key, foreign_said) =
            post_json_text(&client, rpc.clone(), Some(&foreign), with_key).await?;
        let (served_clean, _) = post_json_text(&client, rpc.clone(), None, clean).await?;

        // A body that only resembles such a key reaches its route.
        let mut resembling = Vec::new();
        for params in [
            r#"{"$serde_json":1,"$serde_json::private":2,"$serde_json::private:":3}"#,
            r#"{"$SERDE_JSON::PRIVATE::RawValue":4}"#,
            r#"{"text":"$serde_json::private::RawValue","list":["$serde_json::private::"]}"#,
        ] {
            let body =
                format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{whoami}","params":{params}}}"#);
            resembling.push(post_json_text(&client, rpc.clone(), None, body).await?.0);
        }

        // A body over the limit is not walked: its route refuses it as too
        // large, with the key and without.
        let filler = "x".repeat(2 * 1024 * 1024 + 1024);
        let mut over_the_limit = Vec::new();
        for params in [
            format!(r#"{{"text":"{filler}"}}"#),
            format!(r#"{{"text":"{filler}","$serde_json::private::RawValue":"{{}}"}}"#),
        ] {
            let body =
                format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{whoami}","params":{params}}}"#);
            over_the_limit.push(post_json_text(&client, rpc.clone(), None, body).await?.0);
        }

        let _ = composition.shutdown(server, || async {}, || async {}).await;

        for (id, status, text) in refused {
            assert_eq!(status, 400, "id {id}: {text}");
            let answer: serde_json::Value = serde_json::from_str(&text)?;
            assert_eq!(answer["id"], id, "answered under its own id: {text}");
            assert_eq!(answer["error"]["code"], -32600, "{text}");
            assert_names_the_namespace_only(&text, "a JSON-RPC request");
        }
        for (shape, status, text) in other_shapes {
            assert_eq!(status, 400, "{shape}: {text}");
            let answer: serde_json::Value = serde_json::from_str(&text)?;
            assert_eq!(answer["error"], "reserved_json_key", "{shape}: {text}");
            assert!(answer.get("jsonrpc").is_none(), "{shape}: {text}");
            assert_names_the_namespace_only(&text, shape);
        }
        assert_eq!(
            (foreign_clean, foreign_with_key, served_clean),
            (403, 400, 200),
            "a host this Console does not serve: 403 with a clean body, 400 with the key; the \
             served host with a clean body: 200"
        );
        assert_names_the_namespace_only(&foreign_said, "a host this Console does not serve");
        assert_eq!(resembling, vec![200, 200, 200]);
        assert_eq!(over_the_limit, vec![413, 413]);
        Ok(())
    }

    /// The multipart door: the JSON part of a multipart request is walked
    /// by its handler before it is parsed, and a refused request is
    /// answered as JSON-RPC under its own id. A file part is not JSON: its
    /// bytes are not walked, and an upload larger than the JSON limit
    /// reaches its handler whole.
    #[tokio::test]
    async fn the_multipart_door_walks_its_json_part_and_leaves_an_upload_alone()
    -> Result<(), Box<dyn std::error::Error>> {
        fn multipart(payload: &str, file: Option<&[u8]>) -> (String, Vec<u8>) {
            let boundary = "meta-door-row-boundary";
            let mut body = Vec::new();
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"payload\"\r\n\
                     Content-Type: application/json\r\n\r\n{payload}\r\n"
                )
                .as_bytes(),
            );
            if let Some(file) = file {
                body.extend_from_slice(
                    format!(
                        "--{boundary}\r\nContent-Disposition: form-data; name=\"file:upload-1\"; \
                         filename=\"a.png\"\r\nContent-Type: image/png\r\n\r\n"
                    )
                    .as_bytes(),
                );
                body.extend_from_slice(file);
                body.extend_from_slice(b"\r\n");
            }
            body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
            (format!("multipart/form-data; boundary={boundary}"), body)
        }

        let directory = tempfile::tempdir()?;
        let composition =
            console_drain_test_composition(&directory, GatewayCompatibilityProfile::ConsoleHttp)
                .await?;
        let app = composition
            .runtime()
            .build_reference_app_router(open_console_decisions());
        let composition = composition.activate();
        let binding = GatewayHttpBinding::bind_loopback().await?;
        let base = binding.http_base_url();
        let server = binding.serve(app);
        let client = reqwest::Client::new();
        let url = format!("{base}/console/rpc/multipart");
        let whoami = crate::rpc::CONSOLE_WHOAMI_METHOD;

        let mut answers = Vec::new();
        let with_key = format!(
            r#"{{"jsonrpc":"2.0","id":"multi-1","method":"{whoami}","params":{{"item":"private-notes","$serde_json::private::RawValue":"{{}}"}}}}"#
        );
        let clean =
            format!(r#"{{"jsonrpc":"2.0","id":"multi-2","method":"{whoami}","params":{{}}}}"#);
        // A file whose bytes hold the key's text, small and larger than the
        // JSON limit.
        let mut small_file = br#"{"a":1,"$serde_json::private::RawValue":"{}"}"#.to_vec();
        let mut large_file = small_file.clone();
        large_file.resize(3 * 1024 * 1024, b'x');
        small_file.resize(1024, b'x');
        for (what, payload, file) in [
            ("the JSON part uses the key", with_key.as_str(), None),
            ("a clean request", clean.as_str(), None),
            (
                "a small file that holds the key's text",
                clean.as_str(),
                Some(small_file.as_slice()),
            ),
            (
                "a file over the JSON limit that holds the key's text",
                clean.as_str(),
                Some(large_file.as_slice()),
            ),
        ] {
            let (content_type, body) = multipart(payload, file);
            let response = client
                .post(url.clone())
                .header(reqwest::header::CONTENT_TYPE, content_type)
                .body(body)
                .send()
                .await?;
            let status = response.status().as_u16();
            answers.push((what, status, response.text().await?));
        }
        let _ = composition.shutdown(server, || async {}, || async {}).await;

        let (what, status, text) = &answers[0];
        assert_eq!(*status, 400, "{what}: {text}");
        let answer: serde_json::Value = serde_json::from_str(text)?;
        assert_eq!(answer["id"], "multi-1", "{what}: {text}");
        assert_eq!(answer["error"]["code"], -32600, "{what}: {text}");
        assert_names_the_namespace_only(text, what);

        let (_, clean_status, _) = &answers[1];
        assert_eq!(*clean_status, 200, "a clean multipart request is taken");
        let (_, small_status, small_text) = &answers[2];
        let (what, large_status, large_text) = &answers[3];
        assert!(
            !small_text.contains("$serde_json::private::")
                && !large_text.contains("$serde_json::private::"),
            "a file part is not walked: {small_text} / {large_text}"
        );
        assert_eq!(
            large_status, small_status,
            "{what}: answered as the small file is, by its handler: {large_text}"
        );
        assert_ne!(
            *large_status, 413,
            "{what}: the upload reaches its handler whole: {large_text}"
        );
        Ok(())
    }

    /// One route behind the gateway's walk that answers the JSON body it
    /// was handed and counts that it ran, as a route of a host's own
    /// application would. `limit` is the body limit the route's router
    /// sets for itself, where it sets one.
    fn echo_behind_the_walk(
        limit: Option<usize>,
    ) -> (axum::Router, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let handled = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = std::sync::Arc::clone(&handled);
        let router = axum::Router::new().route(
            "/echo",
            axum::routing::post(move |body: axum::body::Bytes| {
                let counted = std::sync::Arc::clone(&counted);
                async move {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    body
                }
            }),
        );
        let router = match limit {
            Some(limit) => router.layer(axum::extract::DefaultBodyLimit::max(limit)),
            None => router,
        };
        (
            crate::reserved_json_keys::refusing_reserved_json_keys(router),
            handled,
        )
    }

    /// POST `text` as a JSON body to the echo route, in one piece or in
    /// pieces of 64 KiB, and answer the status and the answer's bytes.
    #[allow(clippy::expect_used)]
    async fn post_echo(router: &axum::Router, text: &str, in_pieces: bool) -> (u16, Vec<u8>) {
        use tower::ServiceExt as _;

        let body = if in_pieces {
            let pieces: Vec<Result<axum::body::Bytes, std::io::Error>> = text
                .as_bytes()
                .chunks(64 * 1024)
                .map(|piece| Ok(axum::body::Bytes::copy_from_slice(piece)))
                .collect();
            axum::body::Body::from_stream(futures::stream::iter(pieces))
        } else {
            axum::body::Body::from(text.to_string())
        };
        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/echo")
            .header(axum::http::header::CONTENT_TYPE, "application/json")
            .body(body)
            .expect("a request");
        let response = router.clone().oneshot(request).await.expect("an answer");
        let status = response.status().as_u16();
        let answer = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("the answer's body");
        (status, answer.to_vec())
    }

    /// A JSON body longer than the walk buffers is passed on whole: a route
    /// that takes a longer body is handed it byte for byte, in one piece or
    /// in many.
    #[tokio::test]
    async fn the_reserved_key_walk_of_the_http_door_passes_a_longer_clean_body_on_whole() {
        let (router, handled) = echo_behind_the_walk(Some(8 * 1024 * 1024));
        let body = format!(
            r#"{{"text":"{}","more":[1,2,{{"deep":"café ü"}}]}}"#,
            "x".repeat(3 * 1024 * 1024)
        );
        for in_pieces in [false, true] {
            let (status, answer) = post_echo(&router, &body, in_pieces).await;
            assert_eq!(status, 200, "in pieces: {in_pieces}");
            assert!(
                answer == body.as_bytes(),
                "in pieces: {in_pieces}: the handler is handed the body whole ({} of {} bytes)",
                answer.len(),
                body.len()
            );
        }
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    /// Where a route takes a longer body, the walk follows the body to its
    /// end as it passes: a reserved key anywhere in it, in front of the
    /// walk's own limit or behind it, ends the body, so its handler is
    /// never handed it. The answer names the namespace and holds nothing of
    /// the body. Under the default limit such a body is its route's to
    /// answer, as too large.
    #[tokio::test]
    async fn the_reserved_key_walk_of_the_http_door_follows_a_longer_body_to_its_end() {
        let padding = " ".repeat(3 * 1024 * 1024);
        let long_text = "x".repeat(3 * 1024 * 1024);
        let object = r#"{"item":"private-notes","$serde_json::private::RawValue":"{}"}"#;
        let bodies = [
            (
                "the key in front of the walk's limit, a long text behind it",
                format!(r#"{{"first":{object},"text":"{long_text}"}}"#),
            ),
            (
                "the key behind a long text",
                format!(r#"{{"text":"{long_text}","last":{object}}}"#),
            ),
            (
                "the key behind padding",
                format!(r#"{padding}{{"wrapped":[1,{object}]}}"#),
            ),
        ];

        let (router, handled) = echo_behind_the_walk(Some(8 * 1024 * 1024));
        for (case, body) in &bodies {
            for in_pieces in [false, true] {
                let (status, answer) = post_echo(&router, body, in_pieces).await;
                let said = String::from_utf8_lossy(&answer).into_owned();
                let start: String = said.chars().take(200).collect();
                assert_eq!(status, 400, "{case}, in pieces: {in_pieces}: {start}");
                assert!(
                    said.contains("a key that begins with `$serde_json::private::`"),
                    "{case}, in pieces: {in_pieces}: the answer names the namespace: {start}"
                );
                assert!(
                    !said.contains("private-notes") && !said.contains("RawValue"),
                    "{case}, in pieces: {in_pieces}: the answer holds nothing of the body"
                );
            }
        }
        assert_eq!(
            handled.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "no handler is handed a body with a reserved key"
        );

        let (router, handled) = echo_behind_the_walk(None);
        for (case, body) in &bodies {
            for in_pieces in [false, true] {
                let (status, _answer) = post_echo(&router, body, in_pieces).await;
                assert_eq!(
                    status, 413,
                    "{case}, in pieces: {in_pieces}: under the default limit the route answers"
                );
            }
        }
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    /// The HTTP door measures a JSON body's nesting from the body's own
    /// root. A body whose arrays and objects nest to the bound reaches its
    /// handler as it was sent. One level deeper, at the depths around what
    /// the JSON layer reads and far beyond them, it is answered `400`
    /// before any handler is handed it: with the Console's error body,
    /// which names the bound, or as a JSON-RPC error under the request's id
    /// when the body is a JSON-RPC request. A long body whose nesting
    /// passes the bound behind the walk's own limit is ended there.
    #[tokio::test]
    #[allow(clippy::expect_used)]
    async fn the_http_door_holds_a_json_body_to_the_bound_of_nesting() {
        /// The deepest nesting of arrays and objects that is taken.
        const NESTING_BOUND: usize = meerkat_core::MAX_JSON_NESTING;

        /// A body whose arrays and objects nest `depth` deep.
        fn body_nested(depth: usize) -> String {
            format!(
                "{{\"rows\":{}1{}}}",
                "[".repeat(depth - 1),
                "]".repeat(depth - 1)
            )
        }

        let names_the_bound = format!("arrays and objects nested more than {NESTING_BOUND} deep");
        let (router, handled) = echo_behind_the_walk(Some(8 * 1024 * 1024));

        let body = body_nested(NESTING_BOUND);
        let (status, answer) = post_echo(&router, &body, false).await;
        assert_eq!(status, 200, "nested to the bound");
        assert!(
            answer == body.as_bytes(),
            "the handler is handed the body as it was sent"
        );
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 1);

        for depth in [NESTING_BOUND + 1, 126, 127, 128, 400] {
            let (status, answer) = post_echo(&router, &body_nested(depth), false).await;
            let said = String::from_utf8_lossy(&answer).into_owned();
            assert_eq!(status, 400, "nested {depth} deep: {said}");
            let answer: serde_json::Value =
                serde_json::from_slice(&answer).expect("the Console's error body");
            assert_eq!(
                answer["error"], "json_nested_too_deep",
                "nested {depth} deep: {said}"
            );
            assert!(
                said.contains(&names_the_bound),
                "nested {depth} deep: the answer names the bound: {said}"
            );
            assert!(
                !said.contains("[["),
                "nested {depth} deep: the answer holds nothing of the body: {said}"
            );
        }

        // A JSON-RPC request is answered as one, under its id.
        let request = format!(
            r#"{{"jsonrpc":"2.0","id":"req-7","method":"m","params":{}}}"#,
            body_nested(NESTING_BOUND)
        );
        let (status, answer) = post_echo(&router, &request, false).await;
        assert_eq!(status, 400, "a JSON-RPC request nested past the bound");
        let answer: serde_json::Value = serde_json::from_slice(&answer).expect("a JSON-RPC error");
        assert_eq!(answer["id"], "req-7", "{answer}");
        assert_eq!(answer["error"]["code"], -32600, "{answer}");
        assert!(answer.to_string().contains(&names_the_bound), "{answer}");

        // Behind the walk's own limit, a long body is ended where its
        // nesting passes the bound, in one piece or in many.
        let long = format!(
            r#"{{"text":"{}","last":{}}}"#,
            "x".repeat(3 * 1024 * 1024),
            body_nested(NESTING_BOUND)
        );
        for in_pieces in [false, true] {
            let (status, answer) = post_echo(&router, &long, in_pieces).await;
            let said = String::from_utf8_lossy(&answer).into_owned();
            let start: String = said.chars().take(200).collect();
            assert_eq!(status, 400, "in pieces: {in_pieces}: {start}");
            assert!(
                said.contains(&names_the_bound),
                "in pieces: {in_pieces}: the answer names the bound: {start}"
            );
        }
        assert_eq!(
            handled.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "no handler is handed a body nested past the bound"
        );
    }

    /// The Console's HTTP door walks a body under every content type its
    /// routes take as JSON: a JSON-RPC request with the key, declared as
    /// `application/json+x`, with a parameter, with a `+json` suffix or in
    /// another case, is answered 400 under its own id, as one declared as
    /// `application/json` is.
    #[tokio::test]
    async fn the_http_door_walks_a_json_body_under_every_content_type_its_routes_take()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let composition =
            console_drain_test_composition(&directory, GatewayCompatibilityProfile::ConsoleHttp)
                .await?;
        let app = composition
            .runtime()
            .build_reference_app_router(open_console_decisions());
        let composition = composition.activate();
        let binding = GatewayHttpBinding::bind_loopback().await?;
        let base = binding.http_base_url();
        let server = binding.serve(app);
        let client = reqwest::Client::new();
        let rpc = format!("{base}/console/rpc");
        let whoami = crate::rpc::CONSOLE_WHOAMI_METHOD;
        let body = format!(
            r#"{{"jsonrpc":"2.0","id":"req-ct","method":"{whoami}","params":{{"item":"private-notes","$serde_json::private::RawValue":"{{}}"}}}}"#
        );

        let mut answers = Vec::new();
        for content_type in [
            "application/json",
            "application/json+x",
            "application/json+x; charset=utf-8",
            "application/vnd.api+json",
            "APPLICATION/JSON",
        ] {
            let response = client
                .post(rpc.clone())
                .header(reqwest::header::CONTENT_TYPE, content_type)
                .body(body.clone())
                .send()
                .await?;
            let status = response.status().as_u16();
            answers.push((content_type, status, response.text().await?));
        }

        let _ = composition.shutdown(server, || async {}, || async {}).await;

        for (content_type, status, text) in answers {
            assert_eq!(status, 400, "{content_type}: {text}");
            let answer: serde_json::Value = serde_json::from_str(&text)?;
            assert_eq!(answer["id"], "req-ct", "{content_type}: {text}");
            assert_eq!(answer["error"]["code"], -32600, "{content_type}: {text}");
            assert_names_the_namespace_only(&text, content_type);
        }
        Ok(())
    }

    /// Where every Meta method enters, whatever door handed the request
    /// over, the request is walked as the text it is, in front of its first
    /// parse. A request whose arrays and objects nest deeper than a value is
    /// kept, or that uses a key the JSON layer reserves for itself, is
    /// answered as an invalid request under its own id, whatever its
    /// method, and a notification gets no answer. A request nested to the
    /// bound reaches its method. The methods of this row are the doors
    /// through which a free value reaches a store of Meta's: an assertion's
    /// metadata, an agent's context at a create and at an update, a spawned
    /// member's context, and a message's structured block.
    #[tokio::test]
    async fn the_dispatch_holds_every_method_to_the_entry_check_before_its_first_parse()
    -> Result<(), Box<dyn std::error::Error>> {
        let bound = meerkat_core::MAX_JSON_NESTING;
        let names_the_bound = format!("arrays and objects nested more than {bound} deep");
        // A request whose text nests `depth` deep: the request, its params,
        // and arrays under the member that holds the value.
        let request = |method: &str, member: &str, depth: usize, id: &str| {
            format!(
                r#"{{"jsonrpc":"2.0",{id}"method":"{method}","params":{{"{member}":{}1{}}}}}"#,
                "[".repeat(depth - 2),
                "]".repeat(depth - 2)
            )
        };
        let wait = std::time::Duration::from_secs(5);

        let directory = tempfile::tempdir()?;
        let composition =
            console_drain_test_composition(&directory, GatewayCompatibilityProfile::ConsoleHttp)
                .await?;
        let runtime = composition.runtime();

        let mut refused = Vec::new();
        let mut notifications = Vec::new();
        let mut at_the_bound = Vec::new();
        for (method, member) in [
            ("meta/memory/index", "metadata"),
            ("meta/identity/create", "agents"),
            ("meta/identity/update", "set"),
            ("meta/ensure_member", "context"),
            ("meta/send", "content"),
        ] {
            for depth in [bound + 1, 126, 127, 128, 400] {
                let text = request(method, member, depth, r#""id":"req-7","#);
                let answer =
                    crate::rpc::handle_unified_rpc_json(runtime, &text, wait, None, None).await;
                refused.push((method, depth, answer));
            }
            let text = request(method, member, bound + 1, "");
            notifications.push((
                method,
                crate::rpc::handle_unified_rpc_json(runtime, &text, wait, None, None).await,
            ));
            let text = request(method, member, bound, r#""id":"req-8","#);
            at_the_bound.push((
                method,
                crate::rpc::handle_unified_rpc_json(runtime, &text, wait, None, None).await,
            ));
        }
        let with_the_key = r#"{"jsonrpc":"2.0","id":9,"method":"meta/memory/index","params":{"metadata":{"topic":"private-notes","$serde_json::private::RawValue":"{}"}}}"#;
        let keyed =
            crate::rpc::handle_unified_rpc_json(runtime, with_the_key, wait, None, None).await;

        for (method, depth, text) in refused {
            let answer: serde_json::Value = serde_json::from_str(&text)?;
            assert_eq!(
                answer["id"], "req-7",
                "{method} nested {depth} deep: {text}"
            );
            assert_eq!(
                answer["error"]["code"], -32600,
                "{method} nested {depth} deep: {text}"
            );
            assert!(
                text.contains(&names_the_bound),
                "{method} nested {depth} deep: the answer names the bound: {text}"
            );
            assert!(
                !text.contains("[["),
                "{method} nested {depth} deep: the answer holds nothing of the request: {text}"
            );
        }
        for (method, text) in notifications {
            assert_eq!(text, "", "{method}: a refused notification gets no answer");
        }
        for (method, text) in at_the_bound {
            assert!(
                !text.contains("nested more than"),
                "{method}: a request nested to the bound reaches its method: {text}"
            );
        }
        let answer: serde_json::Value = serde_json::from_str(&keyed)?;
        assert_eq!(answer["id"], 9, "{keyed}");
        assert_eq!(answer["error"]["code"], -32600, "{keyed}");
        assert_names_the_namespace_only(&keyed, "a request with the key at the dispatch");
        Ok(())
    }

    /// The door walks a body under every content type the handlers' JSON
    /// extractor takes, and leaves the others to their routes: the door's
    /// own reading of the declaration and the extractor are asked of one
    /// list, the extractor in this row itself, and answer alike. A body
    /// that the extractor would take and the door did not walk would reach
    /// its handler unchecked. A declaration the extractor's own parser
    /// refuses as malformed is held apart: no handler takes its body, and
    /// the door, which reads a declaration up to its first semicolon, walks
    /// it. The door may walk more than the extractor takes, never less.
    #[tokio::test]
    #[allow(clippy::expect_used)]
    async fn the_http_door_reads_a_content_type_as_the_json_extractor_does() {
        use tower::ServiceExt as _;

        /// Whether a route whose handler takes its body with the JSON
        /// extractor runs for a request with this content type.
        async fn taken_by_the_json_extractor(content_type: &str) -> bool {
            let router = axum::Router::new().route(
                "/probe",
                axum::routing::post(|axum::Json(_): axum::Json<serde_json::Value>| async {
                    "taken"
                }),
            );
            let request = axum::http::Request::builder()
                .method("POST")
                .uri("/probe")
                .header(axum::http::header::CONTENT_TYPE, content_type)
                .body(axum::body::Body::from("{}"))
                .expect("a request");
            router.oneshot(request).await.expect("an answer").status() == axum::http::StatusCode::OK
        }

        let mut taken = 0;
        for content_type in [
            "application/json",
            "application/json; charset=utf-8",
            "APPLICATION/JSON",
            "Application/Json",
            "application/vnd.api+json",
            "application/problem+json; charset=utf-8",
            "application/json+x",
            "application/json+x; charset=utf-8",
            "application/x+json+y",
            "application/json+x+y",
            "application/jsonx",
            "application/x-json",
            "application/+json",
            "application/json+",
            "text/json",
            "text/plain",
            "application/octet-stream",
            "multipart/form-data; boundary=x",
            "application/x-www-form-urlencoded",
        ] {
            let mut headers = axum::http::HeaderMap::new();
            headers.insert(
                axum::http::header::CONTENT_TYPE,
                content_type.parse().expect("a header value"),
            );
            let by_the_extractor = taken_by_the_json_extractor(content_type).await;
            assert_eq!(
                crate::reserved_json_keys::carries_json(&headers),
                by_the_extractor,
                "{content_type}: the door walks it exactly when the extractor takes it"
            );
            if by_the_extractor {
                taken += 1;
            }
        }
        assert!(
            taken >= 6,
            "the list holds content types the extractor takes"
        );
        assert!(
            !crate::reserved_json_keys::carries_json(&axum::http::HeaderMap::new()),
            "no content type"
        );

        // A space in front of the semicolon: the extractor's parser refuses
        // the declaration, and the door walks the body.
        let malformed = "application/json ;charset=utf-8";
        let mut headers = axum::http::HeaderMap::new();
        headers.insert(
            axum::http::header::CONTENT_TYPE,
            malformed.parse().expect("a header value"),
        );
        assert!(
            !taken_by_the_json_extractor(malformed).await,
            "{malformed}: the extractor refuses the declaration"
        );
        assert!(
            crate::reserved_json_keys::carries_json(&headers),
            "{malformed}: the door walks the body"
        );
    }

    /// A host that serves the reference routes itself, on a listener of its
    /// own, has the same walk in front of them as a gateway's listener: a
    /// request whose JSON body uses a key that begins with
    /// `$serde_json::private::` is answered 400 under its own id, and a
    /// clean request reaches its route.
    #[tokio::test]
    async fn a_host_that_serves_the_routes_itself_refuses_a_json_body_with_a_reserved_key()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let composition =
            console_drain_test_composition(&directory, GatewayCompatibilityProfile::ConsoleHttp)
                .await?;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let whoami = crate::rpc::CONSOLE_WHOAMI_METHOD;
        let client = reqwest::Client::new();
        let rpc = format!("{base}/console/rpc");
        let with_key = format!(
            r#"{{"jsonrpc":"2.0","id":"self-1","method":"{whoami}","params":{{"item":"private-notes","$serde_json::private::RawValue":"{{}}"}}}}"#
        );
        let clean =
            format!(r#"{{"jsonrpc":"2.0","id":"self-2","method":"{whoami}","params":{{}}}}"#);

        let (refused, taken) = {
            let serving = composition
                .runtime()
                .serve(listener, open_console_decisions());
            tokio::pin!(serving);
            tokio::select! {
                ended = &mut serving => {
                    return Err(format!("serving ended before the requests: {ended:?}").into());
                }
                answers = async {
                    let refused = post_json_text(&client, rpc.clone(), None, with_key).await;
                    let taken = post_json_text(&client, rpc.clone(), None, clean).await;
                    (refused, taken)
                } => answers,
            }
        };
        let _ = composition.runtime().shutdown().await;
        let (status, text) = refused?;
        assert_eq!(status, 400, "{text}");
        let answer: serde_json::Value = serde_json::from_str(&text)?;
        assert_eq!(answer["id"], "self-1", "{text}");
        assert_eq!(answer["error"]["code"], -32600, "{text}");
        assert_names_the_namespace_only(&text, "a host that serves the routes itself");
        assert_eq!(taken?.0, 200, "a clean request reaches its route");
        Ok(())
    }
}
