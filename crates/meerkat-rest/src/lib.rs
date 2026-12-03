//! meerkat-rest - REST API server for Meerkat
//!
//! Provides HTTP endpoints for running and managing Meerkat agents:
//! - POST /sessions - Create and run a new agent
//! - POST /sessions/:id/messages - Continue an existing session
//! - POST /comms/send - Send a canonical comms command
//! - GET /comms/peers - List peers visible to a session
//! - GET /mob/prefabs - List built-in mob prefab templates
//! - POST /sessions/:id/external-events - Push an external event to a session
//! - GET /sessions/:id - Get session details
//! - GET /sessions/:id/events - SSE stream for agent events
//!
//! # Built-in Tools
//! Built-in tools are configured via the REST config store.
//! When enabled, the REST instance uses its instance-scoped data directory
//! as the project root for task storage and shell working directory.

#![allow(
    dead_code,
    unused_imports,
    clippy::boxed_local,
    clippy::expect_used,
    clippy::implicit_clone,
    clippy::large_futures,
    clippy::redundant_clone,
    clippy::unnested_or_patterns
)]

pub mod allowed_origins;
pub mod auth_endpoints;
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod resumed_run_tests;
mod schedule_host;
pub mod served_hosts;
pub mod webhook;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event, Sse},
    },
    routing::{get, post},
};
use chrono::{DateTime, Utc};
use futures::stream::Stream;
use meerkat::session_runtime::runtime_state::RuntimeCleanupScope;
use meerkat::surface::{
    RequestAdmissionError, RequestContext, RequestTerminal, RequestTerminalResolution,
    SurfaceRequestExecutor, SurfaceSessionRecoveryContext, SurfaceSessionRecoveryOverrides,
    build_recovered_session, noop_request_action, request_action,
    run_runtime_backed_initial_turn_with_machine, split_runtime_backed_eager_create_request,
};
use meerkat::{
    AgentEvent, AgentFactory, FactoryAgentBuilder, LlmClient, MachineSessionArchiveProtocol,
    OutputSchema, PersistentSessionService, ScheduleService, ScheduleToolDispatcher, Session,
    SessionId, SessionService, SessionServiceControlExt, SessionServiceHistoryExt,
    SessionServiceTranscriptEditExt, SystemPromptUpdateRequest, SystemPromptUpdateResult,
    WorkGraphService, encode_llm_client_override_for_service, handle_schedule_tools_call,
    schedule_tools_list,
};
use meerkat_contracts::{
    CommsSendErrorData, CommsSendParams, CommsSendResult, ErrorCode, RuntimeStateResult,
    SessionLocator, SkillsParams, WireError, format_session_ref,
};
use meerkat_core::EventEnvelope;
#[cfg(test)]
use meerkat_core::lifecycle::core_executor::CoreApplyTerminal;
use meerkat_core::lifecycle::core_executor::{
    CoreApplyOutput, CoreExecutor, CoreExecutorBoundaryHandle, CoreExecutorError,
    CoreExecutorInterruptHandle, CoreExecutorPostStopCleanupHandle, CoreExecutorPublicationHandle,
};
use meerkat_core::lifecycle::run_primitive::{CoreRenderable, RunApplyBoundary, RunPrimitive};
use meerkat_core::service::{
    AppendSystemContextRequest as SvcAppendSystemContextRequest,
    CreateSessionRequest as SvcCreateSessionRequest, DeferredPromptPolicy, InitialTurnPolicy,
    ResumeOverrideMask, SessionBuildOptions, SessionControlError, SessionError,
    StartTurnRequest as SvcStartTurnRequest,
};
use meerkat_core::{
    Config, ConfigDelta, ConfigEnvelope, ConfigEnvelopePolicy, ConfigStore, ContentInput,
    FileConfigStore, HookRunOverrides, Provider, RealmSelection, RuntimeBootstrap,
    SessionLlmIdentity, ToolCategoryOverride, agent_event_type, format_verbose_event,
};
#[cfg(feature = "mob")]
use meerkat_mob::MobSessionService as _;
use meerkat_runtime::SessionServiceRuntimeExt as _;
use meerkat_store::{RealmBackend, RealmOrigin};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex, Weak};
use tokio::sync::{broadcast, mpsc};

#[cfg(feature = "mcp")]
use meerkat::{
    AgentToolDispatcher, McpLifecycleAction, McpLifecyclePhase, McpReloadTarget, McpRouter,
    McpRouterAdapter,
};
#[cfg(feature = "mcp")]
use meerkat_core::ToolConfigChangeOperation;
#[cfg(feature = "mcp")]
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(feature = "mcp")]
use std::time::Duration;
#[cfg(feature = "mcp")]
use tokio::sync::RwLock;

// ---------------------------------------------------------------------------
// Live MCP per-session state
// ---------------------------------------------------------------------------

/// After a successful MCP login for `target`, wake the exact operation
/// awaiting it in this server's live sessions
/// ([`McpRouterAdapter::retry_authorized`]). Best effort per session: the
/// login's success stands, and each outcome is logged.
#[cfg(feature = "mcp")]
pub async fn mcp_credential_landed(
    state: &AppState,
    target: &meerkat::McpServerIdentity,
) -> Vec<(
    SessionId,
    Result<meerkat::AuthorizedRetry, meerkat::McpError>,
)> {
    let adapters: Vec<(SessionId, Arc<McpRouterAdapter>)> = state
        .mcp_sessions
        .read()
        .await
        .iter()
        .map(|(session_id, session)| (session_id.clone(), Arc::clone(&session.adapter)))
        .collect();
    let mut outcomes = Vec::with_capacity(adapters.len());
    for (session_id, adapter) in adapters {
        let outcome = adapter.retry_authorized(target).await;
        match &outcome {
            Ok(meerkat::AuthorizedRetry::Staged) => tracing::info!(
                %session_id,
                server = target.server_name(),
                "staged the MCP server awaiting this login"
            ),
            Ok(_) => {}
            Err(error) => tracing::warn!(
                %session_id,
                server = target.server_name(),
                %error,
                "could not stage the MCP server awaiting this login"
            ),
        }
        outcomes.push((session_id, outcome));
    }
    outcomes
}

#[cfg(feature = "mcp")]
pub struct SessionMcpState {
    pub(crate) adapter: Arc<McpRouterAdapter>,
    pub(crate) turn_counter: u32,
    pub(crate) lifecycle_tx: mpsc::UnboundedSender<McpLifecycleAction>,
    pub(crate) lifecycle_rx: mpsc::UnboundedReceiver<McpLifecycleAction>,
    pub(crate) drain_task_running: Arc<AtomicBool>,
}

/// Application state shared across handlers
#[derive(Clone)]
pub struct AppState {
    pub store_path: PathBuf,
    pub max_tokens: u32,
    pub rest_host: Cow<'static, str>,
    pub rest_port: u16,
    /// The origins of the browser pages this server answers
    /// (`[rest] allowed_origins`, read at startup).
    pub rest_allowed_origins: allowed_origins::AllowedOrigins,
    /// The host names this server answers for (`[rest] host` and
    /// `[rest] served_hosts`, read at startup).
    pub rest_served_hosts: served_hosts::ServedHosts,
    /// Whether to enable built-in tools (task management, shell)
    pub enable_builtins: bool,
    /// Whether to enable shell tools (requires enable_builtins=true)
    pub enable_shell: bool,
    /// Project root for file-based task store and shell working directory
    pub project_root: Option<PathBuf>,
    /// Optional context root used by convention-based default skill sources.
    pub context_root: Option<PathBuf>,
    /// Optional user config root used by convention-based default skill sources.
    pub user_config_root: Option<PathBuf>,
    /// Override the resolved LLM client (primarily for tests and embedding).
    pub llm_client_override: Option<Arc<dyn LlmClient>>,
    pub config_store: Arc<dyn ConfigStore>,
    pub event_tx: broadcast::Sender<SessionEvent>,
    /// Session service for managing agent lifecycle.
    pub session_service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
    pub schedule_service: ScheduleService,
    pub workgraph_service: WorkGraphService,
    /// Webhook authentication, resolved once at startup from RKAT_WEBHOOK_SECRET.
    pub webhook_auth: webhook::WebhookAuth,
    pub realm: meerkat_core::RealmId,
    /// Filesystem realm config source used to COMPOSE the realm's parent chain
    /// (workspace head ⊕ home-rooted `global`) into the effective config the
    /// agent build + auth-resolution paths read. Composition is read-only; the
    /// config get/set path stays on the RAW head store (`config_runtime`).
    pub realm_config_source: Arc<dyn meerkat_core::RealmConfigSource>,
    pub instance_id: Option<String>,
    pub backend: String,
    pub resolved_paths: meerkat_core::ConfigResolvedPaths,
    pub expose_paths: bool,
    pub config_runtime: Arc<meerkat_core::ConfigRuntime>,
    pub realm_lease: Arc<tokio::sync::Mutex<Option<meerkat_store::RealmLeaseGuard>>>,
    pub skill_runtime: Option<Arc<meerkat_core::skills::SkillRuntime>>,
    /// Optional v9 runtime adapter for runtime/input endpoints.
    pub runtime_adapter: Arc<meerkat_runtime::MeerkatMachine>,
    #[doc(hidden)]
    pub runtime_pre_admissions: RestRuntimePreAdmissions,
    #[doc(hidden)]
    pub runtime_registration_locks: RestRuntimeRegistrationLocks,
    pub schedule_host: Arc<schedule_host::ScheduleHostState>,
    /// Shared in-process mob lifecycle state for protocol mob operations.
    #[cfg(feature = "mob")]
    pub mob_state: Arc<meerkat_mob_mcp::MobMcpState>,
    /// Per-session MCP adapter state (live MCP mutation).
    #[cfg(feature = "mcp")]
    pub mcp_sessions: Arc<RwLock<std::collections::HashMap<SessionId, SessionMcpState>>>,
    /// The host's local MCP launch boundary: the
    /// [`meerkat::AgentFactory::mcp_stdio_launch_profile`] of the factory
    /// that builds this state's sessions. Each session's live router retains
    /// it, so a live `mcp/add` never launches a stdio server outside it.
    #[cfg(feature = "mcp")]
    pub mcp_stdio_launch_profile: meerkat::McpStdioLaunchProfile,
    /// Request-level cancellation executor.
    pub request_executor: Arc<SurfaceRequestExecutor>,
    /// Complete provider-auth persistence capability shared with the
    /// AgentFactory. REST credential mutations and provider resolution can
    /// never observe the token vault without its matching mutation authority.
    pub provider_auth_persistence: meerkat_providers::auth_store::ProviderAuthPersistence,
    /// Connector client-auth profiles the embedding host installs from its
    /// own configuration (secrets never come from a request).
    pub connector_client_auth_profiles: Vec<meerkat::ConnectorClientAuthProfile>,
    /// Process-local AuthMachine lifecycle registry for auth endpoints.
    pub auth_lease: meerkat_core::handles::GeneratedAuthLeaseHandle,
    /// Provider-runtime registry shared with the AgentFactory's auth
    /// resolution path.
    pub provider_registry: Arc<meerkat_providers::ProviderRuntimeRegistry>,
    /// The host's OS process confinement, as installed on the factory that
    /// builds this state's sessions: the `mcp.toml` files a confined process
    /// can write configure no MCP auth target, and a credential command one
    /// could change is refused. The trusted host by default.
    pub host_confinement: meerkat::HostConfinement,
}

#[derive(Debug, Clone)]
pub struct SessionEvent {
    session_id: SessionId,
    event: EventEnvelope<AgentEvent>,
}

#[derive(Clone)]
struct RestRuntimeExecutorContext {
    llm_client_override: Option<Arc<dyn LlmClient>>,
    event_tx: broadcast::Sender<SessionEvent>,
    session_service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
    workgraph_service: WorkGraphService,
    realm: meerkat_core::RealmId,
    instance_id: Option<String>,
    backend: String,
    config_runtime: Arc<meerkat_core::ConfigRuntime>,
    /// Realm config source for composing the effective config on turn-path model
    /// capability validation (inherited self-hosted model capabilities).
    realm_config_source: Arc<dyn meerkat_core::RealmConfigSource>,
    runtime_adapter: Arc<meerkat_runtime::MeerkatMachine>,
    runtime_pre_admissions: RestRuntimePreAdmissions,
}

impl RestRuntimeExecutorContext {
    /// Compose the active realm chain over the durable head config — the
    /// effective config turn-path model-capability validation must read so an
    /// inherited self-hosted model's capabilities are visible (matches the build
    /// + create paths). Fail-closed.
    async fn effective_config(&self) -> Result<Config, meerkat_core::ConfigError> {
        let head = self
            .config_runtime
            .get()
            .await
            .map_err(|err| meerkat_core::ConfigError::Validation(err.to_string()))?
            .config;
        meerkat_core::EffectiveConfigReader::new(Arc::clone(&self.realm_config_source))
            .effective_config_over_head(&self.realm, head)
            .await
    }
}

struct RestSessionRuntimeExecutor {
    context: RestRuntimeExecutorContext,
    session_id: SessionId,
    actor_witness_slot: Option<meerkat::LiveSessionActorWitnessSlot>,
}

struct RestSessionRuntimeBoundaryHandle {
    context: RestRuntimeExecutorContext,
    session_id: SessionId,
}

#[async_trait::async_trait]
impl CoreExecutorBoundaryHandle for RestSessionRuntimeBoundaryHandle {
    async fn cancel_after_boundary(
        &self,
        expected_run_id: &meerkat_core::lifecycle::RunId,
        _reason: String,
    ) -> Result<(), CoreExecutorError> {
        self.context
            .session_service
            .cancel_after_boundary_with_machine_authority(
                &self.session_id,
                expected_run_id,
                self.context.runtime_adapter.session_control_authority(),
            )
            .await
            .or_else(|err| match err {
                SessionError::NotRunning { .. } => Ok(()),
                err => Err(err),
            })
            .map_err(|err| CoreExecutorError::control_failed_runtime(err.to_string()))
    }

    async fn prepare_turn_boundary_delivery(
        &self,
        expected_run_id: &meerkat_core::lifecycle::RunId,
        delivery: meerkat_core::TurnBoundaryDelivery,
    ) -> Result<
        meerkat_core::lifecycle::CoreBoundaryStageOutput,
        meerkat_core::lifecycle::CoreBoundaryStageError,
    > {
        self.context
            .session_service
            .prepare_live_transient_turn_context_boundary(
                &self.session_id,
                expected_run_id,
                delivery,
            )
            .await
    }
}

struct RestSessionRuntimeInterruptHandle {
    context: RestRuntimeExecutorContext,
    session_id: SessionId,
}

#[async_trait::async_trait]
impl CoreExecutorInterruptHandle for RestSessionRuntimeInterruptHandle {
    async fn hard_cancel_run_if_current(
        &self,
        expected_run_id: &meerkat_core::lifecycle::RunId,
        _reason: String,
    ) -> Result<bool, CoreExecutorError> {
        self.context
            .session_service
            .interrupt_run_with_machine_authority(
                &self.session_id,
                expected_run_id,
                self.context.runtime_adapter.session_control_authority(),
            )
            .await
            .or_else(|err| match err {
                SessionError::NotRunning { .. } => Ok(false),
                err => Err(err),
            })
            .map_err(|err| CoreExecutorError::control_failed_runtime(err.to_string()))
    }

    async fn suspend_run_if_current(
        &self,
        expected_run_id: &meerkat_core::lifecycle::RunId,
        _reason: String,
    ) -> Result<bool, CoreExecutorError> {
        self.context
            .session_service
            .suspend_run_with_machine_authority(
                &self.session_id,
                expected_run_id,
                self.context.runtime_adapter.session_control_authority(),
            )
            .await
            .or_else(|err| match err {
                SessionError::NotRunning { .. } => Ok(false),
                err => Err(err),
            })
            .map_err(|err| CoreExecutorError::control_failed_runtime(err.to_string()))
    }
}

#[doc(hidden)]
pub type RestRuntimePreAdmissions =
    Arc<tokio::sync::Mutex<HashMap<SessionId, Vec<RestRuntimePreAdmissionEntry>>>>;
#[doc(hidden)]
pub type RestRuntimeRegistrationLocks =
    Arc<StdMutex<HashMap<SessionId, Weak<tokio::sync::Mutex<()>>>>>;

#[doc(hidden)]
pub struct RestRuntimePreAdmissionEntry {
    input_id: meerkat_core::lifecycle::InputId,
    admission: meerkat::RuntimeContextAdmissionGuard,
}

#[doc(hidden)]
pub fn default_rest_runtime_pre_admissions() -> RestRuntimePreAdmissions {
    Arc::new(tokio::sync::Mutex::new(HashMap::new()))
}

#[doc(hidden)]
pub fn default_rest_runtime_registration_locks() -> RestRuntimeRegistrationLocks {
    Arc::new(StdMutex::new(HashMap::new()))
}

struct RestRuntimePreAdmissionRegistration {
    pre_admissions: RestRuntimePreAdmissions,
    session_id: SessionId,
    input_ids: Vec<meerkat_core::lifecycle::InputId>,
    release_on_drop: bool,
}

type RestRuntimeRegistrationLockLease =
    meerkat::session_runtime::admission::RuntimeRegistrationLockLease;

impl RestRuntimePreAdmissionRegistration {
    fn new(
        pre_admissions: RestRuntimePreAdmissions,
        session_id: SessionId,
        input_id: meerkat_core::lifecycle::InputId,
    ) -> Self {
        Self {
            pre_admissions,
            session_id,
            input_ids: vec![input_id],
            release_on_drop: true,
        }
    }

    fn track_input_id(&mut self, input_id: meerkat_core::lifecycle::InputId) {
        if !self.input_ids.contains(&input_id) {
            self.input_ids.push(input_id);
        }
    }

    fn disarm(mut self) {
        self.release_on_drop = false;
    }
}

impl Drop for RestRuntimePreAdmissionRegistration {
    fn drop(&mut self) {
        if !self.release_on_drop {
            return;
        }
        let pre_admissions = Arc::clone(&self.pre_admissions);
        let session_id = self.session_id.clone();
        let input_ids = self.input_ids.clone();
        tokio::spawn(async move {
            for input_id in input_ids {
                discard_rest_runtime_pre_admission(&pre_admissions, &session_id, &input_id).await;
            }
        });
    }
}

/// A persisted credential backend under a test's own root: tests keep restart
/// and persistence coverage without touching the user's credentials.
#[cfg(test)]
fn test_credential_store(
    root: &std::path::Path,
) -> meerkat_providers::auth_store::TokenStoreBackend {
    meerkat_providers::auth_store::TokenStoreBackend::File {
        root: root.join("credentials"),
    }
}

/// This crate's unit tests hold an [`AppState`] one test at a time.
///
/// Plain `cargo test` runs the unit tests as threads of one process, as many
/// at once as the host has cores, and nearly every one builds an `AppState`
/// over SQLite stores. The bundled SQLite counts each allocation under one
/// process-wide mutex (its memory statistics, on by default), and states
/// working at once turn that mutex into a convoy. On a 192-core host the
/// suite passed in 43 s one test at a time; with every test at once, and
/// still with eight states at once, it took 580 to 1290 s, creates missed
/// their 10 s bound and explicit stops outlived the runtime's 2 s caller
/// grace (`RuntimeStopInProgress`). nextest runs each test in its own process
/// and never shares the mutex. A test thread takes the permit with the first
/// state it builds and keeps it until the thread exits, so a test that builds
/// a second state (a restart) never waits on itself. The permit belongs to the
/// thread, so a test builds every state on its own thread: under a
/// multi-thread runtime, a state built inside a spawned task (on a worker
/// thread) would wait forever for the permit the test thread holds.
#[cfg(test)]
mod test_state_admission {
    use std::cell::RefCell;

    use tokio::sync::{Semaphore, SemaphorePermit};

    const CONCURRENT_TEST_STATES: usize = 1;

    static PERMITS: Semaphore = Semaphore::const_new(CONCURRENT_TEST_STATES);

    thread_local! {
        static HELD: RefCell<Option<SemaphorePermit<'static>>> = const { RefCell::new(None) };
    }

    pub(super) async fn admit() {
        if HELD.with(|held| held.borrow().is_some()) {
            return;
        }
        let permit = match PERMITS.acquire().await {
            Ok(permit) => permit,
            Err(closed) => unreachable!("the test state permits are never closed: {closed}"),
        };
        HELD.with(|held| *held.borrow_mut() = Some(permit));
    }
}

impl AppState {
    pub async fn load() -> Result<Self, Box<dyn std::error::Error>> {
        Self::load_with_bootstrap_and_options(RuntimeBootstrap::default(), false).await
    }

    /// [`Self::load_from`] with the host's MCP attempt guards installed on
    /// the state's factory (tests only).
    #[cfg(all(test, feature = "mcp"))]
    async fn load_from_with_attempt_guards(
        instance_root: PathBuf,
        attempt_guards: meerkat::McpAttemptGuards,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.state_root = Some(instance_root.join("realms"));
        bootstrap.context.context_root = Some(instance_root.clone());
        bootstrap.context.user_config_root = Some(instance_root.join("user"));
        let credentials = test_credential_store(&instance_root);
        Self::load_from_with_bootstrap_confinement_and_factory(
            instance_root,
            bootstrap,
            false,
            credentials,
            None,
            move |factory| factory.with_mcp_attempt_guards(attempt_guards),
        )
        .await
    }

    #[cfg(test)]
    async fn load_from(instance_root: PathBuf) -> Result<Self, Box<dyn std::error::Error>> {
        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.state_root = Some(instance_root.join("realms"));
        bootstrap.context.context_root = Some(instance_root.clone());
        bootstrap.context.user_config_root = Some(instance_root.join("user"));
        let credentials = test_credential_store(&instance_root);
        Self::load_from_with_bootstrap(instance_root, bootstrap, false, credentials).await
    }

    pub async fn load_with_bootstrap(
        bootstrap: RuntimeBootstrap,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::load_with_bootstrap_and_options(bootstrap, false).await
    }

    pub async fn load_with_bootstrap_and_options(
        bootstrap: RuntimeBootstrap,
        expose_paths: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::load_with_bootstrap_options_and_confinement(bootstrap, expose_paths, None).await
    }

    /// [`Self::load_with_bootstrap_and_options`] with the operator's
    /// `--confinement*` selection, which replaces the realm's composed
    /// `[confinement]` for every launch kind of this process (`None`: the
    /// configuration decides).
    pub async fn load_with_bootstrap_options_and_confinement(
        bootstrap: RuntimeBootstrap,
        expose_paths: bool,
        confinement: Option<meerkat_core::LaunchConfinement>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::load_from_with_bootstrap_and_confinement(
            rest_instance_root(),
            bootstrap,
            expose_paths,
            meerkat_providers::auth_store::TokenStoreBackend::default_auto()?,
            confinement,
        )
        .await
    }

    /// `credentials` is the persisted credential backend: the user's default
    /// for a served instance, and one under the instance root for a test, so
    /// a test never reads or writes the user's real credentials.
    async fn load_from_with_bootstrap(
        instance_root: PathBuf,
        bootstrap: RuntimeBootstrap,
        expose_paths: bool,
        credentials: meerkat_providers::auth_store::TokenStoreBackend,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::load_from_with_bootstrap_and_confinement(
            instance_root,
            bootstrap,
            expose_paths,
            credentials,
            None,
        )
        .await
    }

    /// [`Self::load_with_bootstrap_options_and_confinement`] with the host's
    /// MCP attempt guards installed on this state's agent factory
    /// ([`meerkat::AgentFactory::with_mcp_attempt_guards`]): each stdio
    /// attempt of its sessions, on their live routers and on the factory's
    /// own routers alike, begins the host's guard first.
    #[cfg(feature = "mcp")]
    pub async fn load_with_bootstrap_options_confinement_and_attempt_guards(
        bootstrap: RuntimeBootstrap,
        expose_paths: bool,
        confinement: Option<meerkat_core::LaunchConfinement>,
        attempt_guards: meerkat::McpAttemptGuards,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::load_from_with_bootstrap_confinement_and_factory(
            rest_instance_root(),
            bootstrap,
            expose_paths,
            meerkat_providers::auth_store::TokenStoreBackend::default_auto()?,
            confinement,
            move |factory| factory.with_mcp_attempt_guards(attempt_guards),
        )
        .await
    }

    async fn load_from_with_bootstrap_and_confinement(
        instance_root: PathBuf,
        bootstrap: RuntimeBootstrap,
        expose_paths: bool,
        credentials: meerkat_providers::auth_store::TokenStoreBackend,
        confinement: Option<meerkat_core::LaunchConfinement>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        Self::load_from_with_bootstrap_confinement_and_factory(
            instance_root,
            bootstrap,
            expose_paths,
            credentials,
            confinement,
            std::convert::identity,
        )
        .await
    }

    /// `customize` finishes the state's agent factory before its sessions
    /// are built with it.
    async fn load_from_with_bootstrap_confinement_and_factory(
        instance_root: PathBuf,
        bootstrap: RuntimeBootstrap,
        expose_paths: bool,
        credentials: meerkat_providers::auth_store::TokenStoreBackend,
        confinement: Option<meerkat_core::LaunchConfinement>,
        customize: impl FnOnce(AgentFactory) -> AgentFactory + Send,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        #[cfg(test)]
        test_state_admission::admit().await;
        let (event_tx, _) = broadcast::channel(256);
        // Realm-id-first dual-root resolution through the storage layout
        // (the single path authority; the layout's realm-root candidates arm
        // the cross-candidate first-start reservation at open). The
        // project-local candidate participates only with an explicit
        // --context-root (see rkat-rpc).
        let invocation_context = bootstrap
            .context
            .context_root
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let meerkat_core::ResolvedStorage {
            layout,
            locator,
            root_choice,
        } = meerkat_core::StorageLayout::resolve(
            meerkat_core::StorageLayoutInputs {
                invocation_context,
                explicit_state_root: bootstrap.realm.state_root.clone(),
                user_config_root: bootstrap.context.user_config_root.clone(),
                default_root: Some(meerkat_core::RealmRootDefault::UserGlobal),
                probe_local_candidate: bootstrap.context.context_root.is_some(),
            },
            &bootstrap.realm,
        )?;
        tracing::info!(
            realm = %locator.realm,
            state_root = %locator.state_root.display(),
            root_choice = ?root_choice,
            "resolved realm storage"
        );
        let realm = locator.realm;
        let realms_root = locator.state_root;
        let instance_id = bootstrap.realm.instance_id.clone();
        let backend_hint = bootstrap
            .realm
            .backend_hint
            .as_deref()
            .and_then(parse_backend_hint);
        let origin_hint = Some(realm_origin_from_selection(&bootstrap.realm.selection));
        let (manifest, persistence) =
            meerkat::storage_provider::open_realm_persistence_with_layout(
                layout.clone(),
                realm.as_str(),
                backend_hint,
                origin_hint,
            )
            .await?;
        let session_store = persistence.session_store();
        let schedule_service = ScheduleService::new(persistence.schedule_store());
        let workgraph_service = WorkGraphService::with_scope(
            persistence.workgraph_store(),
            realm.to_string(),
            meerkat::WorkNamespace::default(),
        );
        let realm_paths = meerkat_store::realm_paths_in(&realms_root, realm.as_str());

        // Shared filesystem realm-config source, composed before the head
        // config store so both route through the SAME doc mapping: the
        // reserved `global` realm maps to the layout's user-global doc
        // (honoring --user-config-root; when no home-like root resolves, a
        // path under the realms root that will never exist — so `global`
        // yields None and behaves like today) and every other realm to its
        // per-realm config. Routing the head store through `config_doc_path`
        // means an explicit --state-root cannot shadow the global document
        // with `<state_root>/global/config.toml`.
        let global_doc = layout
            .global_config_path()
            .unwrap_or_else(|| realms_root.join("__no_global__").join("config.toml"));
        let fs_realm_config_source = meerkat_store::FilesystemRealmConfigSource::new(
            realms_root.clone(),
            global_doc,
            meerkat_models::canonical(),
        );
        let head_config_doc = fs_realm_config_source.config_doc_path(&realm);
        let realm_config_source: Arc<dyn meerkat_core::RealmConfigSource> =
            Arc::new(fs_realm_config_source);

        let resolved_paths = meerkat_core::ConfigResolvedPaths {
            root: realm_paths.root.display().to_string(),
            manifest_path: realm_paths.manifest_path.display().to_string(),
            config_path: head_config_doc.display().to_string(),
            sessions_sqlite_path: Some(realm_paths.sessions_sqlite_path.display().to_string()),
            sessions_jsonl_dir: realm_paths.sessions_jsonl_dir.display().to_string(),
        };
        // The head document composes with the same ancestors as at start, so
        // a config write cannot cut the realm from their `[confinement]`.
        let base_config_store: Arc<dyn ConfigStore> = Arc::new(
            FileConfigStore::new(head_config_doc.clone(), meerkat_models::canonical())
                .with_realm_chain(realm.clone(), Arc::clone(&realm_config_source)),
        );
        let config_store: Arc<dyn ConfigStore> = Arc::new(meerkat_core::TaggedConfigStore::new(
            base_config_store,
            meerkat_core::ConfigStoreMetadata {
                realm_id: Some(realm.to_string()),
                instance_id: instance_id.clone(),
                backend: Some(manifest.backend.as_str().to_string()),
                resolved_paths: Some(resolved_paths.clone()),
            },
        ));
        let config_runtime = Arc::new(meerkat_core::ConfigRuntime::new(
            Arc::clone(&config_store),
            realm_paths.root.join("config_state.json"),
        ));
        let lease = meerkat_store::start_realm_lease_in(
            &realms_root,
            realm.as_str(),
            instance_id.as_deref(),
            "rkat-rest",
        )
        .await?;

        // Compose the head realm's parent chain into the effective config the
        // agent build + auth-resolution paths read. The HEAD config is the raw
        // head store (authoritative); the source supplies only ancestor docs
        // (the `global` tail). Composition is read-only; `config get/set` use
        // the RAW head store (`config_runtime`), so an inherited entry is never
        // durably flattened into a child doc.
        let head_config = config_store.get().await.map_err(|err| {
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("failed to read head realm config: {err}"),
            )) as Box<dyn std::error::Error>
        })?;
        let mut config = meerkat_core::EffectiveConfigReader::new(Arc::clone(&realm_config_source))
            .effective_config_over_head(&realm, head_config)
            .await
            .map_err(|err| {
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("failed to compose effective config for realm '{realm}': {err}"),
                )) as Box<dyn std::error::Error>
            })?;
        if let Err(err) = config.apply_env_overrides() {
            tracing::warn!("Failed to apply env overrides: {}", err);
        }
        // The operator's flags replace the documents' `[confinement]`.
        config.apply_cli_overrides(meerkat_core::config::CliOverrides {
            confinement,
            ..meerkat_core::config::CliOverrides::default()
        });
        if let Err(err) = config.validate(meerkat_models::canonical()) {
            return Err(Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("Invalid config: {err}"),
            )));
        }
        // #1813: a realm that declares multi-process hosting refuses to start
        // when its stores cannot provide it.
        persistence
            .require_hosting_mode(config.storage.hosting_mode())
            .map_err(|err| Box::new(err) as Box<dyn std::error::Error>)?;

        let store_path = persistence
            .store_path()
            .map(std::path::Path::to_path_buf)
            .unwrap_or_else(|| match manifest.backend {
                meerkat_store::RealmBackend::Jsonl => realm_paths.sessions_jsonl_dir.clone(),
                meerkat_store::RealmBackend::Memory => realm_paths.root.clone(),
                meerkat_store::RealmBackend::Sqlite => realm_paths.root.clone(),
            });

        let enable_builtins = config.tools.builtins_enabled;
        let enable_shell = config.tools.shell_enabled;
        // Whether this host's agents may write a schedule that creates a
        // session, from the host's own configuration.
        schedule_service
            .allow_agent_session_creation(config.tools.agent_schedules_may_create_sessions);

        let max_tokens = config.agent.resolved_max_tokens_per_turn();
        let rest_host = Cow::Owned(config.rest.host.clone());
        let rest_port = config.rest.port;
        let rest_allowed_origins =
            allowed_origins::AllowedOrigins::new(&config.rest.allowed_origins);
        let rest_served_hosts =
            served_hosts::ServedHosts::new(&config.rest.host, &config.rest.served_hosts);

        // Shared TokenStore: attach to the factory AND to AppState so the
        // OAuth write-path handlers (auth/login/complete, auth/profile/
        // create, auth/logout) can read/write the same persisted
        // credentials as the factory's resolve_binding path.
        //
        // A persisted store that cannot be opened is a startup fault, not a
        // signal to silently run ephemeral: that would launder a real auth
        // backend failure into apparent "no credentials". Propagate the typed
        // TokenStoreError and fail REST startup.
        let credential_store_input = meerkat::HostConfinement::credential_store_input(&credentials);
        let provider_auth_persistence = credentials.open_with_refresh_authority()?;
        let mut factory = AgentFactory::new(store_path.clone())
            .with_provider_auth_persistence(provider_auth_persistence.clone())
            .session_store(session_store.clone())
            .runtime_root(realm_paths.root.clone())
            .builtins(enable_builtins)
            .shell(enable_shell)
            .workgraph(config.tools.workgraph_enabled)
            .schedule(config.tools.schedule_enabled);
        let conventions_context_root = bootstrap.context.context_root.clone();
        let conventions_user_root = bootstrap.context.user_config_root.clone();
        let task_project_root = conventions_context_root
            .clone()
            .unwrap_or_else(|| instance_root.clone());
        factory = factory.project_root(task_project_root.clone());
        // The host's OS process confinement over --context-root: the
        // workspace preset never grants the instance root.
        let host_confinement = meerkat::HostConfinement::resolve(
            &config.confinement,
            conventions_context_root.as_deref(),
        )?;
        // A start whose confined processes could change the realm state, the
        // user config document or the credential store is refused before it
        // serves.
        let mut host_inputs = meerkat::HostConfinement::host_inputs(
            &realms_root,
            layout.global_config_path().as_deref(),
        );
        host_inputs.extend(credential_store_input);
        host_confinement.admit_host_inputs(&host_inputs)?;
        let convention_sources = meerkat::HostConfinement::convention_sources(
            conventions_context_root.as_deref(),
            bootstrap.context.user_config_root.as_deref(),
        );
        host_confinement.log_startup(&host_inputs, &convention_sources);
        meerkat::HostConfinement::log_unread_project_sections(
            conventions_context_root.as_deref(),
            &config,
            &head_config_doc,
            layout.global_config_path().as_deref(),
        );
        // The agents' in-process file tools never write the host's inputs,
        // the realm's own documents or the convention sources, in any
        // confinement mode. Without --context-root the tools are rooted in
        // the instance root and the factory reads its hooks and skills from
        // that root, so its convention sources are the ones declared.
        // The host's limits on its sessions' shell processes, read once
        // from the four operational variables. A variable that is set to
        // something the host cannot take refuses the start.
        let shell_limits = meerkat::ShellHostLimits::from_host_environment()?;
        factory = factory
            .with_host_confinement(&host_confinement)
            .with_shell_limits(shell_limits)
            .with_protected_host_inputs(
                &host_inputs,
                &meerkat::HostConfinement::realm_documents(&realm_paths.root),
                &meerkat::HostConfinement::convention_sources(
                    Some(&task_project_root),
                    bootstrap.context.user_config_root.as_deref(),
                ),
            );
        if let Some(context_root) = conventions_context_root {
            factory = factory.context_root(context_root);
        }
        if let Some(user_root) = bootstrap.context.user_config_root.clone() {
            factory = factory.user_config_root(user_root);
        }

        // The embedding host's finishing touches (its MCP attempt guards).
        let factory = customize(factory);
        // The limits in force, as the factory holds them.
        tracing::info!("{}", factory.shell_limits());
        let skill_runtime = factory.build_skill_runtime(&config).await?;
        let provider_registry = factory.provider_runtime_registry();
        // Each session's live router launches inside the factory's own
        // local MCP launch boundary.
        #[cfg(feature = "mcp")]
        let mcp_stdio_launch_profile = factory.mcp_stdio_launch_profile().clone();

        let max_sessions = config.max_sessions();
        #[cfg(feature = "mob")]
        let mob_host_config = config.mob_host.clone();
        let builder =
            FactoryAgentBuilder::new_with_config_store(factory, config, Arc::clone(&config_store))
                .with_realm_inheritance(Arc::clone(&realm_config_source), realm.clone());
        // Capture the mob tools slot before the builder is consumed into the session service.
        // We set the actual factory after mob_state is constructed (circular dep break).
        #[cfg(feature = "mob")]
        let mob_tools_slot = Arc::clone(&builder.default_mob_tools);
        meerkat::surface::set_default_schedule_tools(
            &builder,
            Some(Arc::new(ScheduleToolDispatcher::new(
                schedule_service.clone(),
            ))),
        );
        meerkat::surface::set_default_workgraph_tools(
            &builder,
            Some(Arc::new(meerkat::WorkGraphToolSurface::new(
                workgraph_service.clone(),
            ))),
        );
        meerkat::surface::set_default_workgraph_namespace_grant(
            &builder,
            Some(workgraph_service.namespace_grant().clone()),
        );
        #[cfg(feature = "mob")]
        let (runtime_delivery_inbox, continuation_bindings) = (
            persistence.runtime_delivery_inbox(),
            persistence.continuation_bindings(),
        );
        let (session_service, runtime_adapter) =
            meerkat::surface::build_runtime_backed_service_with_default_reconfigure_host(
                builder,
                max_sessions,
                persistence,
                realm_paths.root.join("config_state.json"),
            )?;
        let auth_lease = runtime_adapter.generated_auth_lease_handle();
        #[cfg(feature = "mob")]
        let mob_session_service = session_service.clone();
        #[cfg(feature = "mob")]
        let mob_schedule_service = schedule_service.clone();

        Ok(Self {
            store_path,
            max_tokens,
            rest_host,
            rest_port,
            rest_allowed_origins,
            rest_served_hosts,
            enable_builtins,
            enable_shell,
            project_root: Some(task_project_root),
            context_root: bootstrap.context.context_root.clone(),
            user_config_root: conventions_user_root,
            llm_client_override: None,
            config_store,
            event_tx,
            session_service,
            schedule_service,
            workgraph_service: workgraph_service.clone(),
            webhook_auth: webhook::WebhookAuth::from_env(),
            realm,
            realm_config_source,
            instance_id,
            backend: manifest.backend.as_str().to_string(),
            resolved_paths,
            expose_paths,
            config_runtime,
            realm_lease: Arc::new(tokio::sync::Mutex::new(Some(lease))),
            skill_runtime,
            runtime_adapter: runtime_adapter.clone(),
            runtime_pre_admissions: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            runtime_registration_locks: Arc::new(StdMutex::new(HashMap::new())),
            schedule_host: Arc::new(schedule_host::ScheduleHostState::default()),
            #[cfg(feature = "mob")]
            mob_state: {
                let acceptor_service: Arc<dyn meerkat_mob::MobSessionService> =
                    mob_session_service.clone();
                let controlling_acceptor =
                    meerkat_mob::ControllingAcceptorConfig::from_mob_host_config(
                        &mob_host_config,
                        acceptor_service,
                    )
                    .map_err(|detail| {
                        std::io::Error::new(std::io::ErrorKind::InvalidInput, detail)
                    })?;
                let mut state = meerkat_mob_mcp::MobMcpState::new_with_runtime_adapter(
                    mob_session_service,
                    Some(runtime_adapter),
                    // A16: the local REST console is the owning operator
                    // (phase 5 explicit mint, DEC-P5E-8).
                    meerkat_mob::MobControlPrincipal::Owner,
                )?
                .with_persistent_storage_root(Some(realm_paths.root.clone()))
                .with_workgraph_service(Some(workgraph_service.clone()));
                if let Some(acceptor) = controlling_acceptor {
                    state = state.with_controlling_acceptor(acceptor);
                }
                let state = state.into_shared();
                // The members of these mobs hold the schedule tools installed
                // over the schedule service: their schedule writes are judged
                // by the mobs' own wiring.
                mob_schedule_service.attach_write_judge(Arc::new(
                    meerkat_mob_mcp::MobScheduleWriteJudge::new(&state),
                ));
                // fork_off and council outcomes are submitted durably to the
                // service's delivery owner, which resolves members and
                // confirms jobs through this state.
                if let Err(error) =
                    state.bind_continuations(runtime_delivery_inbox, &continuation_bindings)
                {
                    tracing::warn!(%error, "fork_off and council run in the turn: continuation owner not bound");
                }
                state.start_workgraph_flow_reconciler();
                *mob_tools_slot
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(
                    meerkat_mob_mcp::AgentMobToolSurfaceFactory::new(Arc::clone(&state)),
                ));
                state
            },
            #[cfg(feature = "mcp")]
            mcp_sessions: Arc::new(RwLock::new(std::collections::HashMap::new())),
            #[cfg(feature = "mcp")]
            mcp_stdio_launch_profile,
            request_executor: Arc::new(SurfaceRequestExecutor::new(
                std::time::Duration::from_secs(5),
            )),
            provider_auth_persistence,
            connector_client_auth_profiles: Vec::new(),
            auth_lease,
            provider_registry,
            host_confinement,
        })
    }

    pub fn oauth_flow_authority(
        &self,
    ) -> Arc<dyn meerkat_providers::oauth_flow::OAuthFlowAuthority> {
        self.runtime_adapter.oauth_flow_authority()
    }

    pub fn token_store(&self) -> Arc<dyn meerkat_providers::auth_store::TokenStore> {
        self.provider_auth_persistence.token_store()
    }

    fn runtime_executor_context(&self) -> RestRuntimeExecutorContext {
        RestRuntimeExecutorContext {
            llm_client_override: self.llm_client_override.clone(),
            event_tx: self.event_tx.clone(),
            session_service: self.session_service.clone(),
            workgraph_service: self.workgraph_service.clone(),
            realm: self.realm.clone(),
            instance_id: self.instance_id.clone(),
            backend: self.backend.clone(),
            config_runtime: self.config_runtime.clone(),
            realm_config_source: Arc::clone(&self.realm_config_source),
            runtime_adapter: self.runtime_adapter.clone(),
            runtime_pre_admissions: self.runtime_pre_admissions.clone(),
        }
    }
}

impl RestSessionRuntimeExecutor {
    fn new(context: RestRuntimeExecutorContext, session_id: SessionId) -> Self {
        Self {
            context,
            session_id,
            actor_witness_slot: None,
        }
    }

    fn new_exact(
        context: RestRuntimeExecutorContext,
        session_id: SessionId,
        actor_witness_slot: meerkat::LiveSessionActorWitnessSlot,
    ) -> Self {
        Self {
            context,
            session_id,
            actor_witness_slot: Some(actor_witness_slot),
        }
    }
}

async fn ensure_rest_session_runtime_executor(
    state: &AppState,
    session_id: &SessionId,
) -> Result<(), meerkat_runtime::RuntimeDriverError> {
    ensure_rest_session_runtime_executor_over(&state.runtime_executor_context(), session_id).await
}

/// [`ensure_rest_session_runtime_executor`] over the executor context alone,
/// for a caller that holds no [`AppState`] (the schedule host).
async fn ensure_rest_session_runtime_executor_over(
    context: &RestRuntimeExecutorContext,
    session_id: &SessionId,
) -> Result<(), meerkat_runtime::RuntimeDriverError> {
    let executor = Box::new(RestSessionRuntimeExecutor::new(
        context.clone(),
        session_id.clone(),
    ));
    context
        .runtime_adapter
        .ensure_session_with_executor(session_id.clone(), executor)
        .await
}

async fn ensure_rest_session_runtime_executor_for_actor_slot(
    state: &AppState,
    session_id: &SessionId,
    actor_witness_slot: meerkat::LiveSessionActorWitnessSlot,
) -> Result<(), meerkat_runtime::RuntimeDriverError> {
    ensure_rest_session_runtime_executor_for_actor_slot_over(
        &state.runtime_executor_context(),
        session_id,
        actor_witness_slot,
    )
    .await
}

/// [`ensure_rest_session_runtime_executor_for_actor_slot`] over the executor
/// context alone.
async fn ensure_rest_session_runtime_executor_for_actor_slot_over(
    context: &RestRuntimeExecutorContext,
    session_id: &SessionId,
    actor_witness_slot: meerkat::LiveSessionActorWitnessSlot,
) -> Result<(), meerkat_runtime::RuntimeDriverError> {
    let executor = Box::new(RestSessionRuntimeExecutor::new_exact(
        context.clone(),
        session_id.clone(),
        actor_witness_slot,
    ));
    context
        .runtime_adapter
        .ensure_session_with_executor(session_id.clone(), executor)
        .await
}

/// Prepare a REST runtime under the caller-held per-session registration lock.
/// A persisted-only session is materialized with the exact admission reserved
/// for this input before the executor is attached, so startup reconciliation
/// never races an apply-time recovery path.
async fn prepare_rest_session_runtime_executor_locked(
    state: &AppState,
    session_id: &SessionId,
    input_id: &meerkat_core::lifecycle::InputId,
) -> Result<(), meerkat_runtime::RuntimeDriverError> {
    prepare_rest_session_runtime_executor_over_locked(
        &state.runtime_executor_context(),
        session_id,
        input_id,
    )
    .await
}

/// [`prepare_rest_session_runtime_executor_locked`] over the executor context
/// alone: the one preparation every door of this host goes through, the
/// schedule host's included, which holds no [`AppState`].
async fn prepare_rest_session_runtime_executor_over_locked(
    state: &RestRuntimeExecutorContext,
    session_id: &SessionId,
    input_id: &meerkat_core::lifecycle::InputId,
) -> Result<(), meerkat_runtime::RuntimeDriverError> {
    let mut actor_witness_slot = None;
    if !state
        .session_service
        .has_live_session(session_id)
        .await
        .map_err(runtime_driver_error_from_session_error)?
    {
        let admission = take_rest_runtime_pre_admission(
            &state.runtime_pre_admissions,
            session_id,
            std::slice::from_ref(input_id),
        )
        .await
        .ok_or_else(|| {
            meerkat_runtime::RuntimeDriverError::Internal(format!(
                "persisted-only REST runtime preparation lost admission for input {input_id}"
            ))
        })?;
        // Attaching a persisted-only session: resolve a crash-window
        // provisional tail before the committed read.
        let claim = state
            .session_service
            .grant_session_hosting(session_id)
            .map_err(runtime_driver_error_from_session_error)?;
        state
            .session_service
            .prepare_cold_attach(session_id, claim)
            .await
            .map_err(runtime_driver_error_from_session_error)?;
        // A crash-window tail is settled above. A durable run's open tail at
        // a committed round is continued without a write, so it still stands
        // ahead of the committed boundary and the committed read refuses it.
        // Only that run, which this attach resumes, is read through the
        // committed snapshot: the create below seeds its actor from the
        // continued tail, never from the snapshot, and its own recovery
        // refuses a tail that is not continued. Any other tail (held for
        // reconciliation, or refused) keeps the strict read's refusal, so no
        // run starts over it.
        let continues_open_run = matches!(
            meerkat_runtime::recovery::observe_resumable_run(
                state.session_service.runtime_store().as_ref(),
                session_id,
            )
            .await,
            Ok(Some(_))
        );
        let session = if continues_open_run {
            state
                .session_service
                .load_committed_session_tolerating_tail(session_id)
                .await
        } else {
            state
                .session_service
                .load_authoritative_session(session_id)
                .await
        }
        .map_err(runtime_driver_error_from_session_error)?
        .ok_or(meerkat_runtime::RuntimeDriverError::NotReady {
            state: meerkat_runtime::RuntimeState::Destroyed,
        })?;
        if state
            .session_service
            .session_archived_by_authority(session_id, &session)
            .await
            .map_err(runtime_driver_error_from_session_error)?
        {
            return Err(meerkat_runtime::RuntimeDriverError::NotReady {
                state: meerkat_runtime::RuntimeState::Retired,
            });
        }
        let bindings = state
            .runtime_adapter
            .prepare_bindings(session_id.clone())
            .await
            .map_err(|error| {
                meerkat_runtime::RuntimeDriverError::Internal(format!(
                    "failed to prepare runtime bindings for session {session_id}: {error}"
                ))
            })?;
        let recovered = build_recovered_session(
            session,
            &SurfaceSessionRecoveryOverrides::default(),
            SurfaceSessionRecoveryContext {
                llm_client_override: state
                    .llm_client_override
                    .clone()
                    .map(encode_llm_client_override_for_service),
                runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                realm_id: Some(state.realm.clone()),
                instance_id: state.instance_id.clone(),
                backend: Some(state.backend.clone()),
                config_generation: state.config_runtime.get().await.ok().map(|s| s.generation),
                ..Default::default()
            },
        )
        .map_err(|error| meerkat_runtime::RuntimeDriverError::Internal(error.to_string()))?;
        let exact_actor_witness_slot = meerkat::LiveSessionActorWitnessSlot::default();
        state
            .session_service
            .create_session_with_reserved_admission_and_actor_witness(
                recovered.into_deferred_create_request(),
                admission,
                &exact_actor_witness_slot,
            )
            .await
            .map_err(runtime_driver_error_from_session_error)?;
        actor_witness_slot = Some(exact_actor_witness_slot);
    }
    match actor_witness_slot {
        Some(actor_witness_slot) => {
            ensure_rest_session_runtime_executor_for_actor_slot_over(
                state,
                session_id,
                actor_witness_slot,
            )
            .await
        }
        None => ensure_rest_session_runtime_executor_over(state, session_id).await,
    }
}

fn runtime_driver_error_from_session_error(
    error: SessionError,
) -> meerkat_runtime::RuntimeDriverError {
    // A session whose durable tail is withheld from resume keeps its typed
    // hold through the attach path, as a hosting refusal does.
    if let (Some(hold), Some(session_id)) =
        (error.durable_resume_hold(), durable_hold_session_id(&error))
    {
        return meerkat_runtime::RuntimeDriverError::DurableResumeHeld { session_id, hold };
    }
    match error {
        // Keeps the typed refusal through the attach path (#1813).
        SessionError::ServedElsewhere { id } => {
            meerkat_runtime::RuntimeDriverError::ServedElsewhere { session_id: id }
        }
        SessionError::HostingUnavailable { id } => {
            meerkat_runtime::RuntimeDriverError::HostingUnavailable { session_id: id }
        }
        other => match other.detailed_provider_auth_failure_data() {
            // A rebuild that provider authentication prevented keeps its
            // typed failure, and its detail, through the attach path.
            Some(failure) => {
                meerkat_runtime::RuntimeDriverError::ProviderAuthFailed(Box::new(failure))
            }
            None => meerkat_runtime::RuntimeDriverError::Internal(other.to_string()),
        },
    }
}

/// The session a durable resume hold names, for the session errors that
/// carry one.
fn durable_hold_session_id(error: &SessionError) -> Option<SessionId> {
    match error.primary_error() {
        SessionError::DurableTailHeldForRecovery { id }
        | SessionError::DurableTailRecoveryRefused { id }
        | SessionError::DurableEvidenceQuarantined { id }
        | SessionError::WholeBlobAuditedEndpointDivergence { id } => Some(id.clone()),
        _ => None,
    }
}

fn runtime_executor_attach_error_to_api(error: meerkat_runtime::RuntimeDriverError) -> ApiError {
    if let Some(held) = error
        .durable_hold_session_error()
        .as_ref()
        .and_then(session_durable_hold_api_error)
    {
        return held;
    }
    if let Some(typed) = error
        .teardown_in_progress_session_error()
        .or_else(|| error.hosting_session_error())
        .as_ref()
        .and_then(|session_error| {
            session_busy_api_error(session_error)
                .or_else(|| session_runtime_unavailable_api_error(session_error))
        })
    {
        return typed;
    }
    // A rebuild that provider authentication prevented keeps the answer it
    // had and carries the typed failure as details: HTTP 500
    // `INTERNAL_ERROR`, and the text it was released with, which printed the
    // session error as an internal runtime error (the form the attach path
    // gave it before the failure crossed that path typed).
    if let Some(auth) = error.provider_auth_session_error() {
        let released_text = format!(
            "failed to attach REST runtime executor: {}",
            meerkat_runtime::RuntimeDriverError::Internal(auth.to_string())
        );
        if let Some(typed) = provider_auth_api_error(&auth, "INTERNAL_ERROR", released_text) {
            return typed;
        }
    }
    ApiError::Internal(format!("failed to attach REST runtime executor: {error}"))
}

fn runtime_driver_error_to_session_error(
    error: meerkat_runtime::RuntimeDriverError,
) -> SessionError {
    if let Some(in_progress) = error.teardown_in_progress_session_error() {
        return in_progress;
    }
    if let Some(hosting) = error.hosting_session_error() {
        return hosting;
    }
    if let Some(held) = error.durable_hold_session_error() {
        return held;
    }
    // A reconfiguration refused for its reasoning effort level keeps the
    // typed refusal a refused build has.
    if let Some(refused) = error.reasoning_effort_refused_session_error() {
        return refused;
    }
    // One whose client build provider authentication prevented keeps the
    // typed failure a session build has.
    if let Some(auth) = error.provider_auth_session_error() {
        return auth;
    }
    SessionError::Agent(meerkat_core::AgentError::InternalError(error.to_string()))
}

async fn unregister_rest_runtime_if_new(
    state: &AppState,
    session_id: &SessionId,
    runtime_was_registered: bool,
) -> Result<(), meerkat_runtime::RuntimeDriverError> {
    let lock = rest_runtime_registration_lock(state, session_id);
    let _guard = lock.mutex().lock().await;
    unregister_rest_runtime_if_new_idle_locked(state, session_id, runtime_was_registered).await
}

async fn discard_rebuilt_rest_session(
    state: &AppState,
    session_id: &SessionId,
    runtime_was_registered: bool,
) -> Result<(), SessionError> {
    let lock = rest_runtime_registration_lock(state, session_id);
    let _guard = lock.mutex().lock().await;
    discard_rebuilt_rest_session_locked(state, session_id, runtime_was_registered).await
}

#[cfg(test)]
async fn unregister_runtime_adapter_if_new(
    adapter: &meerkat_runtime::MeerkatMachine,
    session_id: &SessionId,
    runtime_was_registered: bool,
) -> Result<(), meerkat_runtime::RuntimeDriverError> {
    if !runtime_was_registered && adapter.contains_session(session_id).await {
        adapter.unregister_session(session_id).await?;
    }
    Ok(())
}

fn runtime_cleanup_failure_message(
    primary: impl std::fmt::Display,
    cleanup: impl std::fmt::Display,
    session_id: &SessionId,
    operation: &str,
) -> String {
    format!("{primary}; additionally failed to {operation} for session {session_id}: {cleanup}")
}

fn combine_runtime_cleanup_errors(
    primary: meerkat_runtime::RuntimeDriverError,
    cleanup: meerkat_runtime::RuntimeDriverError,
    session_id: &SessionId,
    operation: &str,
) -> meerkat_runtime::RuntimeDriverError {
    meerkat_runtime::RuntimeDriverError::Internal(runtime_cleanup_failure_message(
        primary, cleanup, session_id, operation,
    ))
}

#[cfg(test)]
fn combine_session_error_with_runtime_cleanup(
    primary: SessionError,
    cleanup: meerkat_runtime::RuntimeDriverError,
    session_id: &SessionId,
    operation: &str,
) -> SessionError {
    SessionError::Agent(meerkat_core::AgentError::InternalError(
        runtime_cleanup_failure_message(primary, cleanup, session_id, operation),
    ))
}

#[cfg(test)]
async fn unregister_runtime_adapter_if_new_after_session_error(
    adapter: &meerkat_runtime::MeerkatMachine,
    session_id: &SessionId,
    runtime_was_registered: bool,
    primary: SessionError,
) -> SessionError {
    match unregister_runtime_adapter_if_new(adapter, session_id, runtime_was_registered).await {
        Ok(()) => primary,
        Err(cleanup) => combine_session_error_with_runtime_cleanup(
            primary,
            cleanup,
            session_id,
            "unregister newly prepared REST runtime",
        ),
    }
}

fn rest_runtime_registration_lock(
    state: &AppState,
    session_id: &SessionId,
) -> RestRuntimeRegistrationLockLease {
    rest_runtime_registration_lock_over(&state.runtime_registration_locks, session_id)
}

/// [`rest_runtime_registration_lock`] over the host's lock map alone, for a
/// caller that holds no [`AppState`] (the schedule host).
fn rest_runtime_registration_lock_over(
    registration_locks: &RestRuntimeRegistrationLocks,
    session_id: &SessionId,
) -> RestRuntimeRegistrationLockLease {
    let lock = {
        let mut locks = registration_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(lock) = locks.get(session_id).and_then(Weak::upgrade) {
            lock
        } else {
            let lock = Arc::new(tokio::sync::Mutex::new(()));
            locks.insert(session_id.clone(), Arc::downgrade(&lock));
            lock
        }
    };
    RestRuntimeRegistrationLockLease {
        locks: Arc::clone(registration_locks),
        session_id: session_id.clone(),
        lock,
    }
}

async fn unregister_rest_runtime_if_new_idle_locked(
    state: &AppState,
    session_id: &SessionId,
    runtime_was_registered: bool,
) -> Result<(), meerkat_runtime::RuntimeDriverError> {
    unregister_rest_runtime_if_new_idle_over_locked(
        &state.runtime_executor_context(),
        session_id,
        runtime_was_registered,
    )
    .await
}

/// [`unregister_rest_runtime_if_new_idle_locked`] over the executor context
/// alone.
async fn unregister_rest_runtime_if_new_idle_over_locked(
    state: &RestRuntimeExecutorContext,
    session_id: &SessionId,
    runtime_was_registered: bool,
) -> Result<(), meerkat_runtime::RuntimeDriverError> {
    if runtime_was_registered {
        return Ok(());
    }
    if !state.runtime_adapter.contains_session(session_id).await {
        return Ok(());
    }
    if !state
        .runtime_adapter
        .list_active_inputs(session_id)
        .await?
        .is_empty()
    {
        return Ok(());
    }
    if state
        .runtime_pre_admissions
        .lock()
        .await
        .contains_key(session_id)
    {
        return Ok(());
    }
    // Join the new registration's teardown until terminal. The plain
    // unregister's caller grace answers a saga still completing with
    // `UnregisterInProgress`, which turned an accepted admission into an
    // error and replaced an API error's class with Internal.
    state
        .runtime_adapter
        .unregister_current_session_registration_until_terminal(session_id)
        .await
        .map(|_| ())
}

async fn unregister_rest_runtime_after_api_error_locked(
    state: &AppState,
    session_id: &SessionId,
    runtime_was_registered: bool,
    primary: ApiError,
) -> ApiError {
    match unregister_rest_runtime_if_new_idle_locked(state, session_id, runtime_was_registered)
        .await
    {
        Ok(()) => primary,
        Err(cleanup) => ApiError::Internal(runtime_cleanup_failure_message(
            api_error_message(&primary),
            cleanup,
            session_id,
            "unregister newly prepared REST runtime",
        )),
    }
}

async fn discard_rebuilt_rest_session_locked(
    state: &AppState,
    session_id: &SessionId,
    runtime_was_registered: bool,
) -> Result<(), SessionError> {
    let has_active_inputs = if state.runtime_adapter.contains_session(session_id).await {
        !state
            .runtime_adapter
            .list_active_inputs(session_id)
            .await
            .map_err(runtime_driver_error_to_session_error)?
            .is_empty()
    } else {
        false
    };
    if !has_active_inputs {
        match state.session_service.discard_live_session(session_id).await {
            Ok(()) | Err(SessionError::NotFound { .. }) => {}
            Err(error) => return Err(error),
        }
    }
    unregister_rest_runtime_if_new_idle_locked(state, session_id, runtime_was_registered)
        .await
        .map_err(runtime_driver_error_to_session_error)
}

async fn discard_rebuilt_rest_session_after_api_error_locked(
    state: &AppState,
    session_id: &SessionId,
    runtime_was_registered: bool,
    primary: ApiError,
) -> ApiError {
    match discard_rebuilt_rest_session_locked(state, session_id, runtime_was_registered).await {
        Ok(()) => primary,
        Err(cleanup) => ApiError::Internal(runtime_cleanup_failure_message(
            api_error_message(&primary),
            cleanup,
            session_id,
            "discard rebuilt REST session and unregister its runtime",
        )),
    }
}

/// Take back the runtime of a session whose create failed after it was
/// registered. The session was not archived, so this is the cleanup of a
/// session that stays ([`cleanup_kept_session_runtime`]): it destroys no
/// mob.
async fn cleanup_rest_session_after_api_error(
    state: &AppState,
    session_id: &SessionId,
    primary: ApiError,
    operation: &str,
) -> ApiError {
    match cleanup_kept_session_runtime(state, session_id).await {
        Ok(()) => primary,
        Err(cleanup) => ApiError::Internal(runtime_cleanup_failure_message(
            api_error_message(&primary),
            cleanup,
            session_id,
            operation,
        )),
    }
}

async fn insert_rest_runtime_pre_admission(
    pre_admissions: &RestRuntimePreAdmissions,
    session_id: SessionId,
    input_id: meerkat_core::lifecycle::InputId,
    admission: meerkat::RuntimeContextAdmissionGuard,
) -> Result<(), SessionError> {
    let mut pre_admissions = pre_admissions.lock().await;
    let entries = pre_admissions.entry(session_id.clone()).or_default();
    if entries.iter().any(|entry| entry.input_id == input_id) {
        return Err(SessionError::Busy { id: session_id });
    }
    entries.push(RestRuntimePreAdmissionEntry {
        input_id,
        admission,
    });
    Ok(())
}

async fn take_rest_runtime_pre_admission(
    pre_admissions: &RestRuntimePreAdmissions,
    session_id: &SessionId,
    input_ids: &[meerkat_core::lifecycle::InputId],
) -> Option<meerkat::RuntimeContextAdmissionGuard> {
    if input_ids.is_empty() {
        return None;
    }
    let mut pre_admissions = pre_admissions.lock().await;
    let entries = pre_admissions.get_mut(session_id)?;
    let index = entries
        .iter()
        .position(|entry| input_ids.contains(&entry.input_id))?;
    let entry = entries.remove(index);
    if entries.is_empty() {
        pre_admissions.remove(session_id);
    }
    Some(entry.admission)
}

async fn discard_rest_runtime_pre_admission(
    pre_admissions: &RestRuntimePreAdmissions,
    session_id: &SessionId,
    input_id: &meerkat_core::lifecycle::InputId,
) {
    let mut pre_admissions = pre_admissions.lock().await;
    let Some(entries) = pre_admissions.get_mut(session_id) else {
        return;
    };
    if let Some(index) = entries.iter().position(|entry| &entry.input_id == input_id) {
        entries.remove(index);
    }
    if entries.is_empty() {
        pre_admissions.remove(session_id);
    }
}

/// Returns the detached cleanup task's handle; production callers detach it,
/// tests await it.
fn spawn_rest_runtime_pre_admission_rekey_and_cleanup(
    state: AppState,
    session_id: SessionId,
    from_input_id: meerkat_core::lifecycle::InputId,
    to_input_id: meerkat_core::lifecycle::InputId,
    handle: meerkat_runtime::completion::CompletionHandle,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        rekey_rest_runtime_pre_admission(
            &state.runtime_pre_admissions,
            &session_id,
            &from_input_id,
            to_input_id.clone(),
        )
        .await;
        let completion = handle.try_wait_with_cleanup_observation().await;
        match completion {
            Ok((_outcome, cleanup_observation)) => {
                match cleanup_rest_runtime_after_completion_outcome(
                    &state,
                    &session_id,
                    cleanup_observation,
                )
                .await
                {
                    Ok(true) => {
                        discard_rest_runtime_pre_admission(
                            &state.runtime_pre_admissions,
                            &session_id,
                            &from_input_id,
                        )
                        .await;
                        discard_rest_runtime_pre_admission(
                            &state.runtime_pre_admissions,
                            &session_id,
                            &to_input_id,
                        )
                        .await;
                    }
                    Ok(false) => {}
                    Err(error) => {
                        tracing::error!(
                            session_id = %session_id,
                            error = %error,
                            "REST runtime completion cleanup failed after background waiter completion"
                        );
                    }
                }
            }
            Err(error) => {
                if rest_runtime_wait_failure_releases_pre_admission(&state, &session_id, &error)
                    .await
                {
                    discard_rest_runtime_pre_admission(
                        &state.runtime_pre_admissions,
                        &session_id,
                        &from_input_id,
                    )
                    .await;
                    discard_rest_runtime_pre_admission(
                        &state.runtime_pre_admissions,
                        &session_id,
                        &to_input_id,
                    )
                    .await;
                }
                tracing::warn!(
                    session_id = %session_id,
                    error = %error,
                    "REST runtime completion waiter failed before completion cleanup"
                );
            }
        }
    })
}

fn wrap_rest_runtime_completion_cleanup(
    state: AppState,
    session_id: SessionId,
    handle: meerkat_runtime::completion::CompletionHandle,
) -> meerkat_runtime::completion::CompletionHandle {
    handle.with_resultful_completion_cleanup(move |completion| async move {
        let Ok(cleanup_observation) = completion else {
            return Ok(());
        };
        cleanup_rest_runtime_after_completion_outcome(&state, &session_id, cleanup_observation)
            .await
            .map(|_| ())
            .map_err(|error| {
                meerkat_runtime::completion::CompletionWaitError::AuthorityUnavailable(format!(
                    "REST runtime completion cleanup failed for {session_id}: {error}"
                ))
            })
    })
}

fn rest_completion_cleanup_error(
    session_id: &SessionId,
    error: impl std::fmt::Display,
) -> meerkat_runtime::completion::CompletionWaitError {
    meerkat_runtime::completion::CompletionWaitError::AuthorityUnavailable(format!(
        "REST runtime completion cleanup failed for {session_id}: {error}"
    ))
}

async fn rest_runtime_wait_failure_releases_pre_admission_result(
    state: &AppState,
    session_id: &SessionId,
    error: &meerkat_runtime::completion::CompletionWaitError,
) -> Result<bool, meerkat_runtime::completion::CompletionWaitError> {
    state
        .runtime_adapter
        .resolve_runtime_completion_wait_failure(session_id, error)
        .await
        .map(|authority| authority.releases_pre_admission())
        .map_err(|authority_error| {
            meerkat_runtime::completion::CompletionWaitError::AuthorityUnavailable(format!(
                "{error}; REST runtime wait-failure cleanup authority unavailable for {session_id}: {authority_error}"
            ))
        })
}

async fn cleanup_rest_runtime_after_completion_outcome(
    state: &AppState,
    session_id: &SessionId,
    cleanup_observation: meerkat_runtime::completion::CompletionCleanupObservation,
) -> Result<bool, SessionError> {
    let runtime_registration_lock = rest_runtime_registration_lock(state, session_id);
    let _runtime_registration_guard = runtime_registration_lock.mutex().lock().await;
    // Body-free: a failed run that keeps its provisional tail leaves the
    // physical head past the committed boundary, and a body read would mask
    // the run's own error with the tail's revision conflict.
    let archived_now =
        committed_source_archived(&state.session_service, session_id).await? == Some(true);
    let live_session = if archived_now {
        meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionLiveSessionObservation::NotObserved
    } else if state.session_service.has_live_session(session_id).await? {
        meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionLiveSessionObservation::Present
    } else {
        meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionLiveSessionObservation::Absent
    };
    let runtime_termination_cleanup = cleanup_observation
        .proves_runtime_termination_for(session_id)
        && matches!(
            live_session,
            meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionLiveSessionObservation::Absent
        );
    let runtime_termination_proof = cleanup_observation.clone();
    let cleanup_authority = match state
        .runtime_adapter
        .resolve_runtime_completion_cleanup(
            session_id,
            cleanup_observation,
            archived_now,
            live_session,
        )
        .await
    {
        Ok(authority) => authority,
        Err(_error)
            if archived_now && !state.runtime_adapter.contains_session(session_id).await =>
        {
            // Verified archive + absent runtime is the sole benign race.
            return Ok(true);
        }
        Err(_error)
            if runtime_termination_cleanup
                && !state.runtime_adapter.contains_session(session_id).await =>
        {
            // No generated authority named a cleanup here, so this is never
            // the archive's: an archived session whose registration is gone
            // returned above, and a session that is not archived keeps what
            // it owns.
            cleanup_rest_runtime_after_verified_termination(
                state,
                session_id,
                &runtime_termination_proof,
                RuntimeCleanupScope::KeptSession,
            )
            .await?;
            return Ok(true);
        }
        Err(error) => {
            return Err(SessionError::Unsupported(format!(
                "runtime completion cleanup authority failed: {error}"
            )));
        }
    };
    // The machine names the cleanup: none, the runtime's only, or the
    // archive's. This surface hands the action to the one exhaustive mapping
    // every surface shares and chooses nothing. A turn
    // whose apply failed retires the session's live runtime, which its next
    // turn builds again, and leaves the session what it owns: its mobs are
    // destroyed by its archive, never by a failed turn.
    let cleanup_scope = RuntimeCleanupScope::of_completion_action(cleanup_authority.action);
    if let Some(scope) = cleanup_scope {
        match state.session_service.discard_live_session(session_id).await {
            Ok(()) | Err(SessionError::NotFound { .. }) => {}
            Err(error) => return Err(error),
        }
        if runtime_termination_cleanup && !state.runtime_adapter.contains_session(session_id).await
        {
            cleanup_rest_runtime_after_verified_termination(
                state,
                session_id,
                &runtime_termination_proof,
                scope,
            )
            .await?;
        } else {
            cleanup_rest_session_runtime_until_terminal(state, session_id, scope).await?;
        }
    }
    Ok(cleanup_authority.releases_pre_admission())
}

async fn rest_runtime_wait_failure_releases_pre_admission(
    state: &AppState,
    session_id: &SessionId,
    error: &meerkat_runtime::completion::CompletionWaitError,
) -> bool {
    match rest_runtime_wait_failure_releases_pre_admission_result(state, session_id, error).await {
        Ok(release) => release,
        Err(authority_error) => {
            tracing::warn!(
                session_id = %session_id,
                error = %error,
                authority_error = %authority_error,
                "REST runtime pre-admission retained because generated wait-failure authority was unavailable"
            );
            false
        }
    }
}

async fn rekey_rest_runtime_pre_admission(
    pre_admissions: &RestRuntimePreAdmissions,
    session_id: &SessionId,
    from_input_id: &meerkat_core::lifecycle::InputId,
    to_input_id: meerkat_core::lifecycle::InputId,
) {
    if from_input_id == &to_input_id {
        return;
    }
    let mut pre_admissions = pre_admissions.lock().await;
    if let Some(entries) = pre_admissions.get_mut(session_id)
        && let Some(entry) = entries
            .iter_mut()
            .find(|entry| &entry.input_id == from_input_id)
    {
        entry.input_id = to_input_id;
    }
}

async fn require_rest_session_exists_for_read(
    state: &AppState,
    session_id: &SessionId,
) -> Result<(), Response> {
    state
        .session_service
        .read(session_id)
        .await
        .map(|_| ())
        .map_err(|err| {
            (
                StatusCode::NOT_FOUND,
                Json(json!({"error": err.to_string()})),
            )
                .into_response()
        })
}

/// `config` MUST be the composed effective config (see
/// [`effective_config_for_state`]) so an inherited self-hosted/custom model alias
/// resolves the same way the agent build path sees it.
fn resolve_validation_identity(
    config: &Config,
    model: &str,
    provider: Option<meerkat_core::Provider>,
) -> Result<SessionLlmIdentity, String> {
    let registry = config.model_registry(meerkat_models::canonical()).ok();
    let entry = registry.as_ref().and_then(|registry| registry.entry(model));
    if let (Some(registry), Some(provider)) = (registry.as_ref(), provider)
        && let Some(reason) = registry.provider_override_mismatch_reason(provider, model)
    {
        return Err(reason);
    }
    let provider = provider
        .or_else(|| entry.map(|entry| entry.provider))
        .ok_or_else(|| {
            format!("model '{model}' requires an explicit provider or a registered model owner")
        })?;
    let self_hosted_server_id = if provider == meerkat_core::Provider::SelfHosted {
        Some(
            entry
                .and_then(|entry| entry.self_hosted.as_ref())
                .map(|server| server.server_id.clone())
                .ok_or_else(|| {
                    format!("self-hosted model '{model}' requires a registered self-hosted alias")
                })?,
        )
    } else {
        None
    };

    Ok(SessionLlmIdentity {
        model: model.to_string(),
        provider,
        self_hosted_server_id,
        provider_params: None,
        auth_binding: None,
    })
}

/// Resolve the no-hint create-session model from the CURRENT durable config
/// through the canonical typed facade resolver shared by every surface.
///
/// Resolved at request time rather than cached at server construction: REST
/// config is mutable for the server's lifetime (`PUT`/`PATCH /config` via
/// `ConfigRuntime`) and the session build path already re-reads the latest
/// config per build, so a startup snapshot would silently diverge from the
/// config the built agent actually uses. A config read failure is propagated
/// as a typed fault, never laundered into a fallback default.
async fn resolve_default_model(state: &AppState) -> Result<String, ApiError> {
    // Compose the realm chain so an operator default model inherited from an
    // ancestor realm (e.g. `[agent].model` / `[models].*` in `global`) is honored
    // instead of silently substituting the catalog default.
    let config = effective_config_for_state(state).await.map_err(|err| {
        ApiError::Internal(format!("failed to compose realm config chain: {err}"))
    })?;
    resolve_rest_create_session_model(&config, None, None, None)
        .map(|resolution| resolution.model)
        .map_err(|err| ApiError::Configuration(err.to_string()))
}

fn resolve_rest_create_session_model(
    config: &Config,
    model: Option<String>,
    provider: Option<Provider>,
    auth_binding: Option<meerkat_core::AuthBindingRef>,
) -> Result<meerkat::CreateSessionModelResolution, meerkat::CreateSessionModelResolutionError> {
    meerkat::resolve_create_session_model(
        config,
        meerkat::CreateSessionModelResolutionRequest {
            model,
            provider,
            auth_binding,
        },
    )
}

fn create_session_model_resolution_error_to_api(
    error: meerkat::CreateSessionModelResolutionError,
) -> ApiError {
    if error.is_configuration_fault() {
        ApiError::Configuration(error.to_string())
    } else {
        ApiError::BadRequest(error.to_string())
    }
}

async fn resolve_rest_create_session_model_for_state(
    state: &AppState,
    model: Option<String>,
    provider: Option<Provider>,
    auth_binding: Option<meerkat_core::AuthBindingRef>,
) -> Result<meerkat::CreateSessionModelResolution, ApiError> {
    let config = effective_config_for_state(state).await.map_err(|err| {
        ApiError::Internal(format!("failed to compose realm config chain: {err}"))
    })?;
    resolve_rest_create_session_model(&config, model, provider, auth_binding)
        .map_err(create_session_model_resolution_error_to_api)
}

#[derive(Debug, Clone)]
enum PromptVideoInputValidationError {
    InvalidBlock(String),
    UnsupportedCapability(meerkat_core::UnsupportedModelCapabilityEvidence),
}

impl PromptVideoInputValidationError {
    #[cfg(test)]
    fn unsupported_evidence(&self) -> Option<&meerkat_core::UnsupportedModelCapabilityEvidence> {
        match self {
            Self::UnsupportedCapability(evidence) => Some(evidence),
            Self::InvalidBlock(_) => None,
        }
    }
}

impl std::fmt::Display for PromptVideoInputValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidBlock(message) => f.write_str(message),
            Self::UnsupportedCapability(evidence) => evidence.fmt(f),
        }
    }
}

fn inline_video_registry_unavailable_evidence(
    identity: &SessionLlmIdentity,
) -> meerkat_core::UnsupportedModelCapabilityEvidence {
    meerkat_core::UnsupportedModelCapabilityEvidence::inline_video(
        identity.provider,
        identity.model.clone(),
        meerkat_core::UnsupportedModelCapabilityReason::CapabilityRegistryUnavailable,
    )
}

fn require_inline_video_support(
    config: &Config,
    identity: &SessionLlmIdentity,
) -> Result<(), meerkat_core::UnsupportedModelCapabilityEvidence> {
    let Ok(registry) = config.model_registry(meerkat_models::canonical()) else {
        return Err(inline_video_registry_unavailable_evidence(identity));
    };

    registry.require_inline_video_for_provider(identity.provider, &identity.model)
}

/// `config` MUST be the composed effective config so an inherited self-hosted
/// model's inline-video capability is visible.
fn validate_prompt_video_input(
    config: &Config,
    prompt: &ContentInput,
    identity: &SessionLlmIdentity,
) -> Result<(), PromptVideoInputValidationError> {
    let blocks = match prompt {
        ContentInput::Text(_) => return Ok(()),
        ContentInput::Blocks(blocks) => blocks,
    };

    meerkat_core::validate_inline_video_blocks(blocks)
        .map_err(PromptVideoInputValidationError::InvalidBlock)?;

    if meerkat_core::has_video(blocks) {
        require_inline_video_support(config, identity)
            .map_err(PromptVideoInputValidationError::UnsupportedCapability)?;
    }

    Ok(())
}

/// Production wrapper: compose the active realm chain, then resolve the
/// validation identity against the EFFECTIVE config so an inherited
/// (ancestor-realm) self-hosted/custom model alias resolves like the agent build
/// path. A compose failure is surfaced as a typed validation error (fail-closed).
async fn resolve_validation_identity_for_state(
    state: &AppState,
    model: &str,
    provider: Option<meerkat_core::Provider>,
) -> Result<SessionLlmIdentity, String> {
    let config = effective_config_for_state(state)
        .await
        .map_err(|err| err.to_string())?;
    resolve_validation_identity(&config, model, provider)
}

/// Production wrapper: compose the active realm chain, then validate prompt video
/// input against the EFFECTIVE config (inherited self-hosted model capabilities).
async fn validate_prompt_video_input_for_state(
    state: &AppState,
    prompt: &ContentInput,
    identity: &SessionLlmIdentity,
) -> Result<(), PromptVideoInputValidationError> {
    let config = effective_config_for_state(state).await.map_err(|err| {
        PromptVideoInputValidationError::InvalidBlock(format!(
            "failed to compose realm config chain: {err}"
        ))
    })?;
    validate_prompt_video_input(&config, prompt, identity)
}

fn prompt_video_input_error_to_api(error: PromptVideoInputValidationError) -> ApiError {
    match error {
        PromptVideoInputValidationError::InvalidBlock(message) => ApiError::BadRequest(message),
        PromptVideoInputValidationError::UnsupportedCapability(evidence) => {
            ApiError::BadRequestWithData {
                message: evidence.to_string(),
                code: "UNSUPPORTED_MODEL_CAPABILITY".to_string(),
                details: evidence.details(),
            }
        }
    }
}

/// Apply callback invoked by `RestSessionRuntimeExecutor::apply` after the
/// generated loop has acquired the service's non-reentrant turn-finalization
/// boundary. Recovery and cleanup below must therefore use the explicit
/// `*_under_runtime_turn_boundary` seams.
async fn apply_runtime_turn_under_runtime_turn_boundary(
    context: &RestRuntimeExecutorContext,
    session_id: &SessionId,
    run_id: meerkat_core::lifecycle::RunId,
    primitive: &RunPrimitive,
    prompt: ContentInput,
) -> Result<CoreApplyOutput, SessionError> {
    if let Some(reason) = primitive.peer_response_terminal_apply_intent_violation() {
        return Err(SessionError::Agent(
            meerkat_core::error::AgentError::InternalError(reason.to_string()),
        ));
    }

    // Body-free: a run resumed over its open provisional tail is applied
    // while the tail moves the physical head past the committed boundary.
    if committed_source_archived(&context.session_service, session_id).await? == Some(true) {
        return Err(SessionError::NotFound {
            id: session_id.clone(),
        });
    }

    let (event_tx, event_rx) = mpsc::channel::<EventEnvelope<AgentEvent>>(100);
    let forwarder = spawn_event_forwarder(
        event_rx,
        context.event_tx.clone(),
        session_id.clone(),
        false,
    );
    let typed_turn_appends = primitive.typed_turn_appends();
    let mut svc_req = SvcStartTurnRequest {
        injected_context: Vec::new(),
        prompt: prompt.clone(),
        system_prompt: None,
        event_tx: Some(event_tx.clone()),
        runtime: meerkat_core::service::StartTurnRuntimeSemantics::new(
            meerkat_core::types::HandlingMode::Queue,
            primitive
                .turn_metadata()
                .and_then(|meta| meta.turn_tool_overlay.clone()),
            primitive.turn_metadata().cloned(),
        )
        .with_work_authorization(
            primitive
                .turn_metadata()
                .and_then(|meta| meta.work_authorization.clone()),
        )
        .with_typed_turn_appends(typed_turn_appends.clone()),
    };
    meerkat::surface::inject_workgraph_attention_turn_overlay(
        context.session_service.as_ref(),
        Some(&context.workgraph_service),
        session_id,
        &mut svc_req,
    )
    .await
    .map_err(|error| {
        SessionError::Agent(meerkat_core::AgentError::InternalError(error.to_string()))
    })?;

    // The session's identity is the committed snapshot's: a run resumed over
    // its open provisional tail is applied while that tail stands, and a run's
    // rounds never change the identity. A read failure is the apply's error,
    // never a skipped validation.
    let session_identity = context
        .session_service
        .load_committed_session_tolerating_tail(session_id)
        .await?
        .and_then(|session| {
            session
                .session_metadata()
                .map(|metadata| metadata.llm_identity())
        });
    if let Some(identity) = session_identity {
        let effective = context.effective_config().await.map_err(|err| {
            SessionError::Agent(meerkat_core::AgentError::ConfigError(err.to_string()))
        })?;
        if let Err(error) = validate_prompt_video_input(&effective, &prompt, &identity) {
            return Err(SessionError::Agent(meerkat_core::AgentError::ConfigError(
                error.to_string(),
            )));
        }
    }

    let boundary = match primitive {
        RunPrimitive::StagedInput(staged) => staged.boundary,
        _ => RunApplyBoundary::Immediate,
    };
    let contributing_input_ids = primitive.contributing_input_ids().to_vec();
    let mut pre_admission = take_rest_runtime_pre_admission(
        &context.runtime_pre_admissions,
        session_id,
        &contributing_input_ids,
    )
    .await;
    let apply_result = if let Some(admission) = pre_admission.take() {
        match context
            .session_service
            .apply_runtime_turn_with_recoverable_reserved_admission(
                session_id,
                run_id.clone(),
                svc_req,
                boundary,
                contributing_input_ids.clone(),
                admission,
            )
            .await
        {
            Ok(output) => Ok(output),
            Err((error, admission)) => {
                drop(admission);
                Err(error)
            }
        }
    } else {
        context
            .session_service
            .apply_runtime_turn(
                session_id,
                run_id.clone(),
                svc_req,
                boundary,
                contributing_input_ids.clone(),
            )
            .await
    };

    let result = apply_result;

    drop(event_tx);
    drain_event_forwarder(session_id, forwarder).await;
    result
}

#[cfg(test)]
async fn apply_runtime_turn(
    context: &RestRuntimeExecutorContext,
    session_id: &SessionId,
    run_id: meerkat_core::lifecycle::RunId,
    primitive: &RunPrimitive,
    prompt: ContentInput,
) -> Result<CoreApplyOutput, SessionError> {
    let _turn_finalization_guard = context
        .session_service
        .acquire_runtime_turn_finalization_guard(session_id)
        .await;
    apply_runtime_turn_under_runtime_turn_boundary(context, session_id, run_id, primitive, prompt)
        .await
}

#[async_trait::async_trait]
impl CoreExecutor for RestSessionRuntimeExecutor {
    fn supports_work_authorization(&self) -> bool {
        true
    }
    fn boundary_handle(&self) -> Option<Arc<dyn CoreExecutorBoundaryHandle>> {
        Some(Arc::new(RestSessionRuntimeBoundaryHandle {
            context: self.context.clone(),
            session_id: self.session_id.clone(),
        }))
    }

    fn interrupt_handle(&self) -> Option<Arc<dyn CoreExecutorInterruptHandle>> {
        Some(Arc::new(RestSessionRuntimeInterruptHandle {
            context: self.context.clone(),
            session_id: self.session_id.clone(),
        }))
    }

    fn publication_handle(&self) -> Option<Arc<dyn CoreExecutorPublicationHandle>> {
        self.actor_witness_slot.as_ref().map(|actor_witness_slot| {
            meerkat::surface::persistent_runtime_publication_handle_for_actor_slot(
                Arc::clone(&self.context.session_service),
                self.session_id.clone(),
                actor_witness_slot.clone(),
            )
        })
    }

    fn machine_managed_post_stop_unregister(&self) -> bool {
        true
    }

    fn post_stop_cleanup_handle(&self) -> Option<Arc<dyn CoreExecutorPostStopCleanupHandle>> {
        Some(
            meerkat::surface::persistent_runtime_post_stop_cleanup_handle(
                Arc::clone(&self.context.session_service),
                self.session_id.clone(),
            ),
        )
    }

    fn turn_finalization_boundary_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorTurnFinalizationBoundaryHandle>> {
        Some(
            meerkat::surface::persistent_runtime_turn_finalization_boundary_handle(
                Arc::clone(&self.context.session_service),
                self.session_id.clone(),
            ),
        )
    }

    /// The one shared facade-owned realization handle.
    fn pre_dequeue_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorPreDequeueHandle>> {
        Some(meerkat::surface::persistent_runtime_pre_dequeue_handle(
            Arc::clone(&self.context.runtime_adapter),
            self.session_id.clone(),
        ))
    }

    fn transcript_notice_handle(
        &self,
    ) -> Option<Arc<dyn meerkat_core::lifecycle::CoreExecutorTranscriptNoticeHandle>> {
        Some(
            meerkat::surface::persistent_runtime_transcript_notice_handle(
                Arc::clone(&self.context.session_service),
                self.session_id.clone(),
            ),
        )
    }

    async fn apply(
        &mut self,
        run_id: meerkat_core::lifecycle::RunId,
        primitive: RunPrimitive,
    ) -> Result<CoreApplyOutput, CoreExecutorError> {
        let prompt = primitive.extract_content_input();

        match apply_runtime_turn_under_runtime_turn_boundary(
            &self.context,
            &self.session_id,
            run_id,
            &primitive,
            prompt,
        )
        .await
        {
            Ok(output) => Ok(output),
            Err(error @ SessionError::NotFound { .. }) => {
                let archived =
                    committed_source_archived(&self.context.session_service, &self.session_id)
                        .await
                        .map_err(CoreExecutorError::apply_failed_from_session_error)?
                        == Some(true);
                if archived {
                    Err(CoreExecutorError::archived_session_requires_teardown(
                        error.to_string(),
                    ))
                } else {
                    Err(CoreExecutorError::session_unavailable_requires_teardown(
                        error.to_string(),
                    ))
                }
            }
            Err(error) => Err(CoreExecutorError::apply_failed_from_session_error(error)),
        }
    }

    async fn reconcile_committed_compaction_projections(
        &mut self,
        intents: &[meerkat_core::CompactionProjectionIntent],
    ) -> Result<(), CoreExecutorError> {
        self.context
            .session_service
            .reconcile_runtime_compaction_projections(&self.session_id, intents.to_vec())
            .await
            .map_err(|error| CoreExecutorError::Internal(error.to_string()))
    }

    async fn acknowledge_compaction_finalization(
        &mut self,
        authority: &meerkat_core::CommittedSessionBoundaryAuthority,
    ) -> Result<(), CoreExecutorError> {
        self.context
            .session_service
            .acknowledge_runtime_compaction_finalization(&self.session_id, authority)
            .await
            .map_err(|error| CoreExecutorError::Internal(error.to_string()))
    }

    async fn checkpoint_committed_session_snapshot(
        &mut self,
        session_snapshot: Arc<Vec<u8>>,
    ) -> Result<(), CoreExecutorError> {
        self.context
            .session_service
            .checkpoint_committed_runtime_session_snapshot_under_runtime_turn_boundary(
                &self.session_id,
                session_snapshot,
            )
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)
    }

    async fn acknowledge_committed_session_boundary(
        &mut self,
        authority: &meerkat_core::CommittedSessionBoundaryAuthority,
    ) -> Result<(), CoreExecutorError> {
        self.context
            .session_service
            .acknowledge_committed_runtime_session_boundary_under_runtime_turn_boundary(
                &self.session_id,
                authority,
            )
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)
    }

    async fn publish_boundary_appends_discarded(
        &mut self,
        discarded: &meerkat_core::event::BoundaryAppendsDiscarded,
    ) -> Result<(), CoreExecutorError> {
        let actor_witness = self
            .actor_witness_slot
            .as_ref()
            .and_then(meerkat::LiveSessionActorWitnessSlot::witness)
            .ok_or_else(|| {
                CoreExecutorError::Internal(format!(
                    "REST runtime {} has no exact service actor publication authority",
                    self.session_id
                ))
            })?;
        self.context
            .session_service
            .publish_boundary_appends_discarded_for_actor(&actor_witness, discarded)
            .await
            .map_err(CoreExecutorError::apply_failed_from_session_error)
    }

    async fn publish_interaction_terminals(
        &mut self,
        events: &[AgentEvent],
    ) -> Result<
        Vec<meerkat_core::lifecycle::core_executor::CoreInteractionTerminalPublicationReceipt>,
        CoreExecutorError,
    > {
        let actor_witness = self
            .actor_witness_slot
            .as_ref()
            .and_then(meerkat::LiveSessionActorWitnessSlot::witness)
            .ok_or_else(|| {
                CoreExecutorError::Internal(format!(
                    "REST runtime {} has no exact service actor publication authority",
                    self.session_id
                ))
            })?;
        self.context
            .session_service
            .publish_interaction_terminals_exact_batch_for_actor(&actor_witness, events)
            .await
            .map_err(|error| CoreExecutorError::Internal(error.to_string()))
    }

    async fn abort_uncommitted_compaction_projections(&mut self) -> Result<(), CoreExecutorError> {
        self.context
            .session_service
            .abort_uncommitted_compaction_projections(&self.session_id)
            .await
            .map_err(|error| CoreExecutorError::Internal(error.to_string()))
    }

    async fn abort_rejected_run_projections(&mut self) -> Result<(), CoreExecutorError> {
        self.context
            .session_service
            .abort_rejected_runtime_run_projections(&self.session_id)
            .await
            .map_err(|error| CoreExecutorError::Internal(error.to_string()))
    }

    async fn cancel_after_boundary(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        self.context
            .session_service
            .cancel_current_after_boundary_with_machine_authority(
                &self.session_id,
                self.context.runtime_adapter.session_control_authority(),
            )
            .await
            .or_else(|err| match err {
                SessionError::NotRunning { .. } => Ok(()),
                err => Err(err),
            })
            .map_err(|err| CoreExecutorError::control_failed_runtime(err.to_string()))
    }

    async fn stop_runtime_executor(&mut self, _reason: String) -> Result<(), CoreExecutorError> {
        Ok(())
    }

    async fn cleanup_after_runtime_stop_terminalized(&mut self) -> Result<(), CoreExecutorError> {
        meerkat::surface::persistent_runtime_post_stop_cleanup_handle(
            Arc::clone(&self.context.session_service),
            self.session_id.clone(),
        )
        .cleanup_after_runtime_stop_terminalized()
        .await
    }
}

fn rest_instance_root() -> PathBuf {
    meerkat_core::runtime_bootstrap::default_surface_instance_root("rest")
}

fn parse_backend_hint(raw: &str) -> Option<RealmBackend> {
    match raw {
        "jsonl" => Some(RealmBackend::Jsonl),
        "memory" => Some(RealmBackend::Memory),
        "sqlite" => Some(RealmBackend::Sqlite),
        _ => None,
    }
}

fn realm_origin_from_selection(selection: &RealmSelection) -> RealmOrigin {
    match selection {
        RealmSelection::Explicit { .. } => RealmOrigin::Explicit,
        RealmSelection::Isolated => RealmOrigin::Generated,
        RealmSelection::WorkspaceDerived { .. } => RealmOrigin::Workspace,
    }
}

/// Resolve an explicit keep_alive override. Returns None when input is None (inherit).
fn resolve_keep_alive(requested: Option<bool>) -> Result<Option<bool>, ApiError> {
    match requested {
        Some(value) => validate_effective_keep_alive(value).map(|()| Some(value)),
        other => Ok(other), // None (inherit) or Some(false) (disable) pass through
    }
}

fn validate_effective_keep_alive(keep_alive: bool) -> Result<(), ApiError> {
    let support = if cfg!(feature = "comms") {
        meerkat::surface::KeepAliveSupport::Available
    } else {
        meerkat::surface::KeepAliveSupport::Unavailable
    };
    meerkat::surface::resolve_keep_alive_for_surface(keep_alive, support)
        .map(|_| ())
        .map_err(ApiError::BadRequest)
}

/// Default keep-alive TTL applied to per-turn metadata when the REST wire
/// carries the boolean `keep_alive: true` override. Mirrors the canonical
/// default used elsewhere in the runtime layer.
const REST_TURN_KEEP_ALIVE_TTL_SECS: u64 = 30;

/// Map the REST wire `Option<bool>` keep-alive request onto the typed
/// tri-state carrier (dogma K13):
///
/// * `Some(true)` -> `Enable(Pinned, ttl = REST_TURN_KEEP_ALIVE_TTL_SECS)` —
///   opts in to a caller-owned keep-alive lifetime for this turn.
/// * `Some(false)` -> explicit `Disable` — must NOT be dropped into preserve.
/// * `None` -> preserve the persisted session intent.
fn resolve_turn_keep_alive_policy(
    requested: Option<bool>,
) -> Option<meerkat_core::lifecycle::run_primitive::KeepAliveDirective> {
    match requested {
        Some(true) => Some(
            meerkat_core::lifecycle::run_primitive::KeepAliveDirective::Enable(
                meerkat_core::lifecycle::run_primitive::KeepAlivePolicy {
                    ttl: std::time::Duration::from_secs(REST_TURN_KEEP_ALIVE_TTL_SECS),
                    policy: meerkat_core::lifecycle::run_primitive::KeepAliveMode::Pinned,
                },
            ),
        ),
        Some(false) => Some(meerkat_core::lifecycle::run_primitive::KeepAliveDirective::Disable),
        None => None,
    }
}

/// Translate the REST wire `Option<Vec<String>>` additional-instructions list
/// into the typed `Option<Vec<TurnInstruction>>` carried on
/// `RuntimeTurnMetadata`. The REST envelope does not carry a role per entry;
/// strings are interpreted as `TurnInstructionKind::User` to match the
/// end-user prompt lineage they originate from.
fn resolve_turn_additional_instructions(
    requested: Option<Vec<String>>,
) -> Option<Vec<meerkat_core::lifecycle::run_primitive::TurnInstruction>> {
    requested.map(|instructions| {
        instructions
            .into_iter()
            .map(
                |body| meerkat_core::lifecycle::run_primitive::TurnInstruction {
                    kind: meerkat_core::lifecycle::run_primitive::TurnInstructionKind::User,
                    body,
                },
            )
            .collect()
    })
}

fn validate_public_peer_meta(peer_meta: Option<&meerkat_core::PeerMeta>) -> Result<(), ApiError> {
    meerkat::surface::validate_public_peer_meta(peer_meta).map_err(ApiError::BadRequest)
}

fn validate_public_surface_metadata(
    labels: Option<&BTreeMap<String, String>>,
    app_context: Option<&Value>,
) -> Result<(), ApiError> {
    meerkat::surface::validate_public_surface_metadata(labels, app_context)
        .map_err(ApiError::BadRequest)
}

/// Create session request — canonical wire contract (K20).
pub use meerkat_contracts::wire::RestCreateSessionRequest as CreateSessionRequest;

fn rest_continue_requires_rebuild(req: &ContinueSessionRequest) -> bool {
    req.model.is_some()
        || req.provider.is_some()
        || req.reasoning_effort.is_some()
        || req.auth_binding.is_some()
        || req.max_tokens.is_some()
        || req.output_schema.is_some()
        || req.structured_output_retries.is_some()
        || req.hooks_override.is_some()
        || req.enable_web_search.is_some()
        || req.comms_name.is_some()
        || req.peer_meta.is_some()
}

fn rest_continue_system_prompts(req: &ContinueSessionRequest) -> Vec<String> {
    req.system_prompt.iter().cloned().collect()
}

/// The provider params a created session's build seats: the request's
/// params with its `reasoning_effort` level folded in by Core's one rule. A
/// request that names the level twice with two different levels is refused.
fn create_session_build_provider_params(
    req: &CreateSessionRequest,
) -> Result<Option<meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>, ApiError> {
    let params = req.provider_params.clone().map(Into::into);
    meerkat_core::resolve_build_provider_params(
        params.as_ref(),
        req.reasoning_effort
            .map(meerkat_core::lifecycle::run_primitive::TurnMetadataOverride::Set),
    )
    .map_err(|error| ApiError::BadRequest(error.to_string()))
}

/// The provider params a continue request's rebuild names, and whether the
/// rebuild claims the session's reasoning effort level: a request that sets
/// or clears the level claims it, so the rebuilt session holds that level
/// (or none) beside its recorded params; a request that names none leaves
/// the recorded level alone.
fn continue_session_build_provider_params(
    req: &ContinueSessionRequest,
) -> Result<
    (
        Option<meerkat_core::lifecycle::run_primitive::ProviderParamsOverride>,
        bool,
    ),
    ApiError,
> {
    use meerkat_contracts::wire::runtime::WireTurnMetadataOverride;
    use meerkat_core::lifecycle::run_primitive::TurnMetadataOverride;
    let level = req.reasoning_effort.clone().map(|level| match level {
        WireTurnMetadataOverride::Set(level) => TurnMetadataOverride::Set(level),
        WireTurnMetadataOverride::Clear => TurnMetadataOverride::Clear,
    });
    let claims_level = level.is_some();
    meerkat_core::resolve_build_provider_params(None, level)
        .map(|params| (params, claims_level))
        .map_err(|error| ApiError::BadRequest(error.to_string()))
}

fn create_session_resume_override_mask(
    req: &CreateSessionRequest,
    keep_alive_override: Option<bool>,
) -> ResumeOverrideMask {
    ResumeOverrideMask {
        model: req.model.is_some(),
        provider: req.provider.is_some(),
        auth_binding: req.auth_binding.is_some(),
        max_tokens: req.max_tokens.is_some(),
        structured_output_retries: req.structured_output_retries.is_some(),
        provider_params: req.provider_params.is_some(),
        reasoning_effort: req.reasoning_effort.is_some(),
        preload_skills: req.preload_skills.is_some(),
        keep_alive: keep_alive_override.is_some(),
        comms_name: req.comms_name.is_some(),
        peer_meta: req.peer_meta.is_some(),
        override_schedule: req.enable_schedule.is_some(),
        override_workgraph: req.enable_workgraph.is_some(),
        override_web_search: req.enable_web_search.is_some(),
        ..Default::default()
    }
}

async fn canonical_skill_keys_for_state(
    state: &AppState,
    skill_refs: Option<Vec<meerkat_core::skills::SkillRef>>,
) -> Result<Option<Vec<meerkat_core::skills::SkillKey>>, ApiError> {
    let params = SkillsParams {
        preload_skills: None,
        skill_refs,
    };

    // Validate the registry builds: invalid source-identity config is
    // surfaced as a typed `BadRequest` even though the helper itself does
    // not consult the registry to canonicalize keys (the runtime skill
    // engine applies remaps at resolution time).
    let snapshot = state
        .config_runtime
        .get()
        .await
        .map_err(config_runtime_err_to_api)?;
    snapshot
        .config
        .skills
        .build_source_identity_registry()
        .map_err(|e| ApiError::BadRequest(format!("Invalid skills config: {e}")))?;

    Ok(params.canonical_skill_keys())
}

/// Continue session request — canonical wire contract (K20).
pub use meerkat_contracts::wire::RestContinueSessionRequest as ContinueSessionRequest;

/// Append one ordinary durable ordered System message to a session — canonical wire contract
/// (K20). The body is the typed [`CoreRenderable`] owner rather than a bare
/// `text` string.
pub use meerkat_contracts::wire::RestAppendSystemContextRequest as AppendSystemContextRequest;

#[derive(Debug, Deserialize)]
pub struct ListSessionsQuery {
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
    /// Repeatable label filter: `?label=env%3Dprod&label=team%3Dinfra`.
    /// Each value is parsed as `key=value` via `split_once('=')`.
    #[serde(default)]
    pub label: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub struct SessionHistoryQuery {
    #[serde(default)]
    pub offset: Option<usize>,
    #[serde(default)]
    pub limit: Option<usize>,
}

/// Session response — canonical wire type from contracts.
pub type SessionResponse = meerkat_contracts::WireRunResult;

/// Usage response — re-export from contracts.
pub type UsageResponse = meerkat_contracts::WireUsage;

/// Session details response — canonical wire contract (K20).
pub use meerkat_contracts::wire::RestSessionDetailsResponse as SessionDetailsResponse;

pub type ScheduleListResponse = meerkat_contracts::wire::ScheduleListResult;
pub type ScheduleOccurrencesResponse = meerkat_contracts::wire::ScheduleOccurrencesResult;

/// API error response
#[derive(Debug, Serialize)]
pub struct ErrorResponse {
    pub error: String,
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

fn workgraph_observability_router() -> Router<AppState> {
    meerkat::workgraph_rest_path_catalog()
        .iter()
        .fold(Router::new(), |router, descriptor| match descriptor.route {
            meerkat::WorkGraphRestRoute::Items => {
                router.route(descriptor.path, get(workgraph_list_items))
            }
            meerkat::WorkGraphRestRoute::Item => {
                router.route(descriptor.path, get(workgraph_get_item))
            }
            meerkat::WorkGraphRestRoute::Ready => {
                router.route(descriptor.path, get(workgraph_ready))
            }
            meerkat::WorkGraphRestRoute::Snapshot => {
                router.route(descriptor.path, get(workgraph_snapshot))
            }
            meerkat::WorkGraphRestRoute::Events => {
                router.route(descriptor.path, get(workgraph_events))
            }
            meerkat::WorkGraphRestRoute::GoalStatus => {
                router.route(descriptor.path, post(workgraph_goal_status))
            }
            meerkat::WorkGraphRestRoute::AttentionList => {
                router.route(descriptor.path, post(workgraph_attention_list))
            }
        })
}

/// Build the REST API router
pub fn router(state: AppState) -> Router {
    let schedule_state = state.clone();
    tokio::spawn(async move {
        if let Err(error) = schedule_state.ensure_schedule_host_started().await {
            tracing::warn!("failed to start REST schedule host: {error}");
        }
    });

    let r = Router::new()
        .route("/help", post(help))
        .route("/sessions", get(list_sessions).post(create_session))
        .route("/sessions/{id}", get(get_session).delete(archive_session))
        .route("/sessions/{id}/history", get(get_session_history))
        .route("/sessions/{id}/interrupt", post(interrupt_session))
        .route("/sessions/{id}/runs/{run_id}/stop", post(stop_session_run))
        .route("/sessions/{id}/status", get(get_runtime_status))
        .route(
            "/sessions/{id}/no_action_record",
            get(get_session_no_action_record),
        )
        .route("/sessions/{id}/system_context", post(append_system_context))
        .route("/sessions/{id}/system_prompt", post(update_system_prompt))
        .route("/sessions/{id}/messages", post(continue_session))
        .route("/sessions/{id}/external-events", post(post_external_event))
        .route(
            "/sessions/{id}/peer-response-terminal",
            post(post_peer_response_terminal),
        )
        .route("/sessions/{id}/events", get(session_events))
        .route("/schedule/tools", get(schedule_tools))
        .route("/schedule/call", post(schedule_call))
        .merge(workgraph_observability_router())
        .route("/schedules", get(list_schedules).post(create_schedule))
        .route(
            "/schedules/{id}",
            get(get_schedule)
                .patch(update_schedule)
                .delete(delete_schedule),
        )
        .route("/schedules/{id}/pause", post(pause_schedule))
        .route("/schedules/{id}/resume", post(resume_schedule))
        .route(
            "/schedules/{id}/occurrences",
            get(list_schedule_occurrences),
        )
        .route("/requests/{request_id}/cancel", post(cancel_request))
        .route("/comms/send", post(comms_send))
        .route("/comms/peers", get(comms_peers))
        .route(
            "/config",
            get(get_config).put(set_config).patch(patch_config),
        )
        .route("/health", get(health_check))
        .route("/skills", get(list_skills))
        .route("/capabilities", get(get_capabilities))
        .route("/runtime/host_info", get(get_runtime_host_info))
        .route("/runtime/capabilities", get(get_runtime_capabilities))
        .route("/runtime/health", get(get_runtime_health))
        .route("/models/catalog", get(get_models_catalog))
        // Phase 4d — auth + realm endpoints.
        .route(
            "/auth/profiles",
            get(crate::auth_endpoints::list_auth_profiles)
                .post(crate::auth_endpoints::create_auth_profile),
        )
        .route(
            "/auth/bindings/{binding_id}",
            get(crate::auth_endpoints::get_auth_profile)
                .delete(crate::auth_endpoints::delete_auth_profile),
        )
        .route(
            "/auth/bindings/{binding_id}/test",
            post(crate::auth_endpoints::test_auth_binding),
        )
        .route(
            "/auth/login/start",
            post(crate::auth_endpoints::start_login),
        )
        .route(
            "/auth/login/complete",
            post(crate::auth_endpoints::complete_login),
        )
        .route(
            "/auth/login/cancel",
            post(crate::auth_endpoints::cancel_login),
        )
        .route(
            "/auth/login/device/start",
            post(crate::auth_endpoints::start_device_login),
        )
        .route(
            "/auth/login/device/complete",
            post(crate::auth_endpoints::complete_device_login),
        )
        .route(
            "/auth/bindings/{binding_id}/status",
            get(crate::auth_endpoints::get_auth_status),
        )
        .route(
            "/auth/bindings/{binding_id}/logout",
            post(crate::auth_endpoints::logout),
        )
        .route("/realms", get(crate::auth_endpoints::list_realms))
        .route("/realms/{id}", get(crate::auth_endpoints::get_realm));

    #[cfg(feature = "mob")]
    let r = r
        .route("/mob/{id}/events", get(mob_event_stream))
        .route("/mob/{id}/spawn-helper", post(mob_spawn_helper))
        .route("/mob/{id}/fork-helper", post(mob_fork_helper))
        .route("/mob/{id}/wait-kickoff", post(mob_wait_kickoff))
        .route("/mob/{id}/wire-members-batch", post(mob_wire_members_batch))
        .route(
            "/mob/{id}/members/{agent_identity}/status",
            get(mob_member_status),
        )
        .route(
            "/mob/{id}/members/{agent_identity}/tool-declaration",
            get(mob_member_tool_declaration).put(mob_apply_member_tool_declaration),
        )
        .route(
            "/mob/{id}/members/{agent_identity}/identity-adoption",
            post(mob_adopt_member_identity_declaration),
        )
        .route(
            "/mob/{id}/members/{agent_identity}/tool-convergence/resolve",
            post(mob_resolve_identity_convergence_block),
        )
        .route(
            "/mob/{id}/members/{agent_identity}/cancel",
            post(mob_force_cancel),
        )
        .route(
            "/mob/{id}/members/{agent_identity}/runs/{run_id}/stop",
            post(mob_stop_member_run),
        )
        .route(
            "/mob/{id}/members/{agent_identity}/respawn",
            post(mob_member_respawn),
        )
        // Phase 7 (SD-2): multi-host OBSERVATION GETs only. Host/grant/live
        // admin stays on RPC/SDK plus CLI; hard-cancel stays RPC/SDK-only
        // (recorded in rest_catalog.rs).
        .route(
            "/mob/{id}/members/{agent_identity}/history",
            get(mob_member_history),
        )
        .route("/mob/{id}/hosts", get(mob_hosts))
        .route("/mob/{id}/route-installs", get(mob_route_installs));

    #[cfg(feature = "mcp")]
    let r = r
        .route("/sessions/{id}/mcp/add", post(mcp_add))
        .route("/sessions/{id}/mcp/remove", post(mcp_remove))
        .route("/sessions/{id}/mcp/reload", post(mcp_reload));

    // Every route, and the answers to a path or a method the router does not
    // know, pass the caller checks: they are layers over the finished router.
    let origins = state.rest_allowed_origins.clone();
    let hosts = state.rest_served_hosts.clone();
    allowed_origins::answering_allowed_origins_only(r.with_state(state), origins).layer(
        axum::middleware::from_fn_with_state(hosts, served_hosts::refuse_host_not_served),
    )
}

// ---------------------------------------------------------------------------
// v9 Runtime / Input endpoints
// ---------------------------------------------------------------------------

/// Helper: get the runtime adapter reference.
fn get_runtime_adapter(state: &AppState) -> &Arc<meerkat_runtime::MeerkatMachine> {
    &state.runtime_adapter
}

async fn session_archived_by_authority(
    state: &AppState,
    session_id: &SessionId,
    session: &Session,
) -> Result<bool, SessionError> {
    state
        .session_service
        .session_archived_by_authority(session_id, session)
        .await
}

/// Body-free archive and presence answer for `session_id`'s committed
/// source: `None` when no committed session exists, otherwise whether the
/// RuntimeStore holds an absorbing archive terminal for it.
///
/// It reads [`PersistentSessionService::observe_live_durable_source`], which
/// applies the archive rule of `session_archived_by_authority` (a rule that
/// never reads the body) and never materializes the session body. A body read
/// of the committed boundary refuses with `TranscriptRevisionConflict` from a
/// durable run's first HeadCanonical round commit until its boundary commit,
/// so a precheck that needs only presence and archive state reads no body. A
/// classification this build does not know is a fault, never presence.
pub(crate) async fn committed_source_archived(
    service: &PersistentSessionService<FactoryAgentBuilder>,
    session_id: &SessionId,
) -> Result<Option<bool>, SessionError> {
    match service.observe_live_durable_source(session_id).await? {
        meerkat::LiveDurableSourceObservation::Absent => Ok(None),
        meerkat::LiveDurableSourceObservation::Archived => Ok(Some(true)),
        meerkat::LiveDurableSourceObservation::Committed { .. } => Ok(Some(false)),
        other => Err(SessionError::Agent(
            meerkat_core::AgentError::InternalError(format!(
                "the durable source of session {session_id} answered a classification this build does not know: {other:?}"
            )),
        )),
    }
}

/// Whether the RuntimeStore holds an absorbing archive terminal for the
/// session, read body-free: an ingress into a running session is not refused
/// by the run's provisional tail.
async fn authoritative_session_archived_response(
    state: &AppState,
    session_id: &SessionId,
) -> Result<bool, Response> {
    committed_source_archived(&state.session_service, session_id)
        .await
        .map(|archived| archived == Some(true))
        .map_err(|err| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({"error": format!("failed to load session archive state: {err}")})),
            )
                .into_response()
        })
}

fn session_metadata_marks_mob_member(session: &Session) -> bool {
    session
        .session_metadata()
        .and_then(|metadata| metadata.peer_meta)
        .is_some_and(|peer_meta| peer_meta.labels.contains_key("mob_id"))
}

fn runtime_state_to_wire(
    state: meerkat_runtime::RuntimeState,
) -> Option<meerkat_contracts::WireRuntimeState> {
    Some(match state {
        meerkat_runtime::RuntimeState::Initializing => {
            meerkat_contracts::WireRuntimeState::Initializing
        }
        meerkat_runtime::RuntimeState::Idle => meerkat_contracts::WireRuntimeState::Idle,
        meerkat_runtime::RuntimeState::Attached => meerkat_contracts::WireRuntimeState::Attached,
        meerkat_runtime::RuntimeState::Running => meerkat_contracts::WireRuntimeState::Running,
        meerkat_runtime::RuntimeState::Retired => meerkat_contracts::WireRuntimeState::Retired,
        meerkat_runtime::RuntimeState::Stopped => meerkat_contracts::WireRuntimeState::Stopped,
        meerkat_runtime::RuntimeState::Destroyed => meerkat_contracts::WireRuntimeState::Destroyed,
        _ => return None,
    })
}

async fn get_runtime_status(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<RuntimeStateResult>, Response> {
    let session_id =
        resolve_session_id_for_state(&id, &state).map_err(IntoResponse::into_response)?;
    let adapter = get_runtime_adapter(&state);
    let runtime_state = adapter.runtime_state(&session_id).await.map_err(|err| {
        (
            StatusCode::NOT_FOUND,
            Json(json!({"error": err.to_string()})),
        )
            .into_response()
    })?;
    let Some(runtime_state) = runtime_state_to_wire(runtime_state) else {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": "runtime state projection is unsupported by this REST surface"})),
        )
            .into_response());
    };
    Ok(Json(RuntimeStateResult {
        state: runtime_state,
    }))
}

fn rest_wire_error(
    code: ErrorCode,
    message: impl Into<std::borrow::Cow<'static, str>>,
) -> Response {
    let status =
        StatusCode::from_u16(code.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(WireError::new(code, message))).into_response()
}

fn rest_wire_error_with_details(
    code: ErrorCode,
    message: impl Into<std::borrow::Cow<'static, str>>,
    details: Option<Value>,
) -> Response {
    let mut error = WireError::new(code, message);
    if let Some(details) = details {
        error = error.with_details(details);
    }
    let status =
        StatusCode::from_u16(code.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(error)).into_response()
}

// ---------------------------------------------------------------------------

/// Health check endpoint
async fn health_check() -> &'static str {
    "ok"
}

/// Query parameters for `GET /mob/{id}/events`.
#[derive(Debug, Deserialize)]
#[cfg(feature = "mob")]
struct MobEventStreamQuery {
    /// Subscribe to a single member's agent events. If absent, subscribes
    /// to the mob-wide event bus covering all members.
    #[serde(default)]
    member: Option<String>,
}

/// GET /mob/{id}/events — SSE stream of mob or per-member agent events.
///
/// If `?member=<agent_identity>` is provided, streams that member's session
/// events. Otherwise streams the mob-wide event bus which merges all
/// member events tagged with [`AttributedEvent`] attribution.
#[cfg(feature = "mob")]
async fn mob_event_stream(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<MobEventStreamQuery>,
) -> Result<Sse<std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>>>, Response>
{
    let mob_id = meerkat_mob::MobId::from(id.as_str());

    let stream: std::pin::Pin<Box<dyn Stream<Item = Result<Event, Infallible>> + Send>> =
        if let Some(member) = query.member {
            // Per-member agent event stream.
            let identity = meerkat_mob::AgentIdentity::from(member.as_str());
            let mut event_stream = state
                .mob_state
                .subscribe_agent_events(&mob_id, &identity)
                .await
                .map_err(|err| mob_rest_error(&err, ApiError::NotFound))?;

            Box::pin(async_stream::stream! {
                match serde_json::to_string(&json!({
                    "mob_id": id,
                    "member": member,
                })) {
                    Ok(data) => yield Ok(Event::default().event("stream_opened").data(data)),
                    Err(e) => {
                        yield Ok(sse_serialization_error_event(&e));
                        return;
                    }
                }

                while let Some(envelope) = futures::StreamExt::next(&mut event_stream).await {
                    let event_type = agent_event_type(&envelope.payload);
                    match serde_json::to_string(&envelope) {
                        Ok(data) => yield Ok(Event::default().event(event_type).data(data)),
                        Err(e) => {
                            yield Ok(sse_serialization_error_event(&e));
                            return;
                        }
                    }
                }

                yield Ok(Event::default().event("done").data("{}"));
            })
        } else {
            // Mob-wide event stream (all members, continuously updated).
            let mut handle = state
                .mob_state
                .subscribe_mob_events(&mob_id)
                .await
                .map_err(|err| mob_rest_error(&err, ApiError::NotFound))?;

            Box::pin(async_stream::stream! {
                match serde_json::to_string(&json!({
                    "mob_id": id,
                })) {
                    Ok(data) => yield Ok(Event::default().event("stream_opened").data(data)),
                    Err(e) => {
                        yield Ok(sse_serialization_error_event(&e));
                        return;
                    }
                }

                while let Some(attributed) = handle.event_rx.recv().await {
                    let event_type = agent_event_type(&attributed.envelope.payload);
                    match serde_json::to_string(&attributed) {
                        Ok(data) => yield Ok(Event::default().event(event_type).data(data)),
                        Err(e) => {
                            yield Ok(sse_serialization_error_event(&e));
                            return;
                        }
                    }
                }

                yield Ok(Event::default().event("done").data("{}"));
            })
        };

    Ok(Sse::new(stream))
}

// ---------------------------------------------------------------------------
// Mob parity endpoints
// ---------------------------------------------------------------------------

#[cfg(feature = "mob")]
use meerkat_contracts::wire::RestMobHelperRequest as SpawnHelperRequest;

#[cfg(feature = "mob")]
fn mob_runtime_mode_from_wire(
    mode: meerkat_contracts::WireMobRuntimeMode,
) -> meerkat_mob::MobRuntimeMode {
    match mode {
        meerkat_contracts::WireMobRuntimeMode::AutonomousHost => {
            meerkat_mob::MobRuntimeMode::AutonomousHost
        }
        meerkat_contracts::WireMobRuntimeMode::TurnDriven => {
            meerkat_mob::MobRuntimeMode::TurnDriven
        }
    }
}

#[cfg(feature = "mob")]
fn mob_backend_kind_from_wire(
    kind: meerkat_contracts::WireMobBackendKind,
) -> meerkat_mob::MobBackendKind {
    match kind {
        meerkat_contracts::WireMobBackendKind::Session => meerkat_mob::MobBackendKind::Session,
        meerkat_contracts::WireMobBackendKind::External => meerkat_mob::MobBackendKind::External,
    }
}

#[cfg(feature = "mob")]
fn mob_fork_context_from_wire(
    context: meerkat_contracts::wire::WireForkContext,
) -> meerkat_mob::ForkContext {
    match context {
        meerkat_contracts::wire::WireForkContext::FullHistory => {
            meerkat_mob::ForkContext::FullHistory
        }
        meerkat_contracts::wire::WireForkContext::LastMessages { count } => {
            meerkat_mob::ForkContext::LastMessages { count }
        }
    }
}

#[cfg(feature = "mob")]
fn mob_helper_outcome_payload(
    mob_id: &meerkat_mob::MobId,
    outcome: &meerkat_mob::BoundedHelperRunOutcome,
) -> Value {
    let helper = &outcome.helper;
    let turn = outcome.turn.result();
    let identity = helper.agent_identity.to_string();
    let mut payload = json!({
        "output": helper.output,
        "tokens_used": helper.tokens_used,
        "agent_identity": helper.agent_identity,
        "member_ref": meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), &identity),
        "bounded_result": helper.bounded_result.to_wire(),
        "session_id": turn.session_id(),
        "usage": turn.usage(),
        "turns": turn.turns(),
        "tool_calls": turn.tool_calls(),
    });
    if let Some(error) = outcome.retirement_error.as_ref() {
        payload["retirement_error"] = Value::String(error.clone());
    }
    payload
}

/// POST /mob/{id}/spawn-helper — spawn a short-lived helper, wait, return result.
#[cfg(feature = "mob")]
async fn mob_spawn_helper(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SpawnHelperRequest>,
) -> Result<Json<Value>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    // #115: the surface must not mint mob-member identity. A missing
    // `agent_identity` fails closed rather than fabricating a synthetic
    // `helper-{uuid}` on the runtime identity path — identity allocation is
    // the mob substrate's responsibility.
    let Some(agent_identity) = req.agent_identity else {
        return Err(ApiError::BadRequest(
            "spawn-helper requires agent_identity; the surface does not allocate member identity"
                .to_string(),
        )
        .into_response());
    };
    let identity = meerkat_mob::AgentIdentity::from(agent_identity);
    let mut options = meerkat_mob::HelperOptions::default();
    if let Some(role) = req.role_name {
        options.role_name = Some(meerkat_mob::ProfileName::from(role));
    }
    options.model_override = req.model_override;
    // Reconstruct the server-owned `origin` provenance as Configured (the client
    // names {realm, binding, profile} only and cannot forge the env-default
    // discriminant that drives is_env_default() credential-resolution authority).
    options.auth_binding = req.auth_binding.map(Into::into);
    options.runtime_mode = req.runtime_mode.map(mob_runtime_mode_from_wire);
    options.backend = req.backend.map(mob_backend_kind_from_wire);
    let result = state
        .mob_state
        .mob_spawn_helper(
            &mob_id,
            identity,
            req.prompt,
            options,
            req.result_label,
            req.max_text_bytes,
        )
        .await
        .map_err(|err| mob_rest_error(&err, ApiError::BadRequest))?;

    Ok(Json(mob_helper_outcome_payload(&mob_id, &result)))
}

#[cfg(feature = "mob")]
use meerkat_contracts::wire::RestMobForkHelperRequest as ForkHelperRequest;

#[cfg(feature = "mob")]
use meerkat_contracts::wire::RestMobWaitRequest as WaitKickoffRequest;

#[cfg(feature = "mob")]
use meerkat_contracts::wire::RestMobWireMembersBatchRequest;

#[cfg(feature = "mob")]
use meerkat_contracts::wire::{
    RestAdoptMemberIdentityDeclarationRequest, RestApplyMemberToolDeclarationRequest,
    RestResolveIdentityConvergenceBlockRequest,
};

#[cfg(feature = "mob")]
fn rest_member_wire_edge(
    edge: meerkat_mob::MemberWireEdge,
) -> meerkat_contracts::MobWireMembersBatchEdge {
    meerkat_contracts::MobWireMembersBatchEdge {
        a: edge.a.to_string(),
        b: edge.b.to_string(),
    }
}

/// POST /mob/{id}/wait-kickoff — wait for autonomous kickoff completion barrier.
#[cfg(feature = "mob")]
async fn mob_wait_kickoff(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: Option<Json<WaitKickoffRequest>>,
) -> Result<Json<Value>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let request = body.map(|Json(value)| value).unwrap_or_default();
    let member_ids = request.member_ids.map(|member_ids| {
        member_ids
            .into_iter()
            .map(|member_id| meerkat_mob::AgentIdentity::from(member_id.as_str()))
            .collect::<Vec<_>>()
    });
    let members = state
        .mob_state
        .mob_wait_kickoff(&mob_id, member_ids, request.timeout_ms)
        .await
        .map_err(|err| mob_rest_error(&err, ApiError::BadRequest))?;

    Ok(Json(json!({ "members": members })))
}

/// POST /mob/{id}/wire-members-batch — wire local member edges through MobHandle.
#[cfg(feature = "mob")]
async fn mob_wire_members_batch(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<RestMobWireMembersBatchRequest>,
) -> Result<Json<meerkat_contracts::MobWireMembersBatchResult>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let edges = req
        .edges
        .into_iter()
        .map(|edge| {
            (
                meerkat_mob::AgentIdentity::from(edge.a),
                meerkat_mob::AgentIdentity::from(edge.b),
            )
        })
        .collect::<Vec<_>>();
    let report = state
        .mob_state
        .handle_for(&mob_id)
        .await
        .map_err(|err| mob_rest_error(&err, ApiError::BadRequest))?
        .wire_members_batch(edges)
        .await
        .map_err(|err| mob_rest_error(&err, ApiError::BadRequest))?;

    Ok(Json(meerkat_contracts::MobWireMembersBatchResult {
        requested: report.requested,
        wired: report
            .wired
            .into_iter()
            .map(rest_member_wire_edge)
            .collect(),
        already_wired: report
            .already_wired
            .into_iter()
            .map(rest_member_wire_edge)
            .collect(),
    }))
}

/// POST /mob/{id}/fork-helper — fork from a member's context, wait, return result.
#[cfg(feature = "mob")]
async fn mob_fork_helper(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<ForkHelperRequest>,
) -> Result<Json<Value>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let source_identity = meerkat_mob::AgentIdentity::from(req.source_member_id.as_str());
    // #115: the surface must not mint mob-member identity (no synthetic
    // `fork-{uuid}` fallback).
    let Some(agent_identity) = req.agent_identity else {
        return Err(ApiError::BadRequest(
            "fork-helper requires agent_identity; the surface does not allocate member identity"
                .to_string(),
        )
        .into_response());
    };
    let identity = meerkat_mob::AgentIdentity::from(agent_identity);
    let fork_context = req
        .fork_context
        .map(mob_fork_context_from_wire)
        .unwrap_or(meerkat_mob::ForkContext::FullHistory);
    let mut options = meerkat_mob::HelperOptions::default();
    if let Some(role) = req.role_name {
        options.role_name = Some(meerkat_mob::ProfileName::from(role));
    }
    options.model_override = req.model_override;
    // Reconstruct the server-owned `origin` provenance as Configured (the client
    // names {realm, binding, profile} only and cannot forge the env-default
    // discriminant that drives is_env_default() credential-resolution authority).
    options.auth_binding = req.auth_binding.map(Into::into);
    options.runtime_mode = req.runtime_mode.map(mob_runtime_mode_from_wire);
    options.backend = req.backend.map(mob_backend_kind_from_wire);
    let result = state
        .mob_state
        .mob_fork_helper(
            &mob_id,
            &source_identity,
            identity,
            req.prompt,
            fork_context,
            options,
            req.result_label,
            req.max_text_bytes,
        )
        .await
        .map_err(|err| mob_rest_error(&err, ApiError::BadRequest))?;

    Ok(Json(mob_helper_outcome_payload(&mob_id, &result)))
}

/// GET /mob/{id}/members/{agent_identity}/status — member execution snapshot.
#[cfg(feature = "mob")]
async fn mob_member_status(
    State(state): State<AppState>,
    Path((id, agent_identity)): Path<(String, String)>,
) -> Result<Json<Value>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let identity = meerkat_mob::AgentIdentity::from(agent_identity.as_str());
    let snapshot = state
        .mob_state
        .mob_member_status(&mob_id, &identity)
        .await
        .map_err(|err| mob_rest_error(&err, ApiError::BadRequest))?;
    let member_ref = meerkat_contracts::WireMemberRef::encode(mob_id.as_str(), identity.as_str());
    let result = snapshot
        .to_member_status_result(member_ref)
        .map_err(|err| mob_rest_error(&err, ApiError::Internal))?;
    Ok(Json(json!(result)))
}

#[cfg(feature = "mob")]
async fn rest_member_tool_convergence(
    state: &AppState,
    mob_id: &meerkat_mob::MobId,
    identity: &meerkat_mob::AgentIdentity,
    desired_revision: u64,
) -> Result<meerkat_contracts::WireIdentityConvergenceStatus, Response> {
    use meerkat_mob::{IdentityConvergenceStatus, IdentityStoredObservation};

    let status = match state
        .mob_state
        .mob_identity_convergence_status(mob_id, identity)
        .await
        .map_err(|error| mob_rest_error(&error, ApiError::BadRequest))?
    {
        IdentityStoredObservation::Valid(status) => status,
        IdentityStoredObservation::Missing => IdentityConvergenceStatus {
            identity: identity.clone(),
            intent_revision: Some(desired_revision),
            active_intent_revision: None,
            lease_epoch: None,
            decision: None,
            observed_at_ms: 0,
            detail: None,
        },
        IdentityStoredObservation::Unsupported { detail, .. }
        | IdentityStoredObservation::Malformed { detail, .. } => {
            return Err(ApiError::Internal(format!(
                "identity convergence status is unavailable: {detail}"
            ))
            .into_response());
        }
    };
    Ok(status.to_wire())
}

/// GET /mob/{id}/members/{agent_identity}/tool-declaration - read the durable
/// declaration and a fresh identity convergence projection.
#[cfg(feature = "mob")]
async fn mob_member_tool_declaration(
    State(state): State<AppState>,
    Path((id, agent_identity)): Path<(String, String)>,
) -> Result<Json<meerkat_contracts::MobMemberToolDeclarationResult>, Response> {
    use meerkat_mob::{IdentityIntent, IdentityStoredObservation};

    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let identity = meerkat_mob::AgentIdentity::from(agent_identity.as_str());
    let record = match state
        .mob_state
        .mob_identity_intent(&mob_id, &identity)
        .await
        .map_err(|error| mob_rest_error(&error, ApiError::BadRequest))?
    {
        IdentityStoredObservation::Valid(record) => record,
        IdentityStoredObservation::Missing => {
            return Err(
                ApiError::BadRequest("member has no durable identity intent".to_string())
                    .into_response(),
            );
        }
        IdentityStoredObservation::Unsupported { detail, .. }
        | IdentityStoredObservation::Malformed { detail, .. } => {
            return Err(ApiError::Internal(detail).into_response());
        }
    };
    let declaration = match &record.intent {
        IdentityIntent::Present { member, .. } => member.material.member_tool_declaration(),
        IdentityIntent::Absent { .. } => {
            return Err(
                ApiError::BadRequest("member desired presence is absent".to_string())
                    .into_response(),
            );
        }
    };
    let convergence =
        rest_member_tool_convergence(&state, &mob_id, &identity, record.intent_revision).await?;
    Ok(Json(meerkat_contracts::MobMemberToolDeclarationResult {
        mob_id: mob_id.to_string(),
        agent_identity: identity.to_string(),
        desired_intent_revision: record.intent_revision,
        declaration: declaration.to_wire(),
        convergence,
    }))
}

/// PUT /mob/{id}/members/{agent_identity}/tool-declaration - apply one
/// revision-fenced durable declaration update.
#[cfg(feature = "mob")]
async fn mob_apply_member_tool_declaration(
    State(state): State<AppState>,
    Path((id, agent_identity)): Path<(String, String)>,
    Json(request): Json<RestApplyMemberToolDeclarationRequest>,
) -> Result<Json<meerkat_contracts::MobApplyMemberToolDeclarationResult>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let declaration: meerkat_mob::MemberToolDeclaration =
        request
            .declaration
            .try_into()
            .map_err(|error: meerkat_mob::IdentityIntentError| {
                ApiError::BadRequest(error.to_string()).into_response()
            })?;
    let request_id = meerkat_mob::MemberToolMutationId::new(request.request_id)
        .map_err(|error| ApiError::BadRequest(error.to_string()).into_response())?;
    let result = state
        .mob_state
        .mob_apply_member_tool_declaration(
            &mob_id,
            meerkat_mob::ApplyMemberToolDeclaration {
                mob_id: mob_id.clone(),
                agent_identity: meerkat_mob::AgentIdentity::from(agent_identity.as_str()),
                request_id,
                expected_intent_revision: request.expected_intent_revision,
                declaration,
                convergence: request.convergence.into(),
            },
        )
        .await
        .map_err(|error| mob_rest_error(&error, ApiError::BadRequest))?;
    Ok(Json(
        meerkat_contracts::MobApplyMemberToolDeclarationResult {
            commit: result.commit.to_wire(),
            convergence: result.convergence.to_wire(),
        },
    ))
}

/// POST /mob/{id}/members/{agent_identity}/identity-adoption - adopt one
/// already-realized member under an explicit expected-absent precondition.
#[cfg(feature = "mob")]
async fn mob_adopt_member_identity_declaration(
    State(state): State<AppState>,
    Path((id, agent_identity)): Path<(String, String)>,
    Json(request): Json<RestAdoptMemberIdentityDeclarationRequest>,
) -> Result<Json<meerkat_contracts::MobAdoptMemberIdentityDeclarationResult>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let declaration: meerkat_mob::AdoptMemberIdentityDeclaration =
        meerkat_contracts::MobAdoptMemberIdentityDeclarationParams {
            mob_id: id,
            agent_identity,
            request_id: request.request_id,
            precondition: request.precondition,
            declaration_scope: request.declaration_scope,
            declaration_revision: request.declaration_revision,
            session: request.session,
            member: request.member,
            wiring_custody: request.wiring_custody,
            owned_wiring: request.owned_wiring,
            convergence: request.convergence,
        }
        .try_into()
        .map_err(|error: meerkat_mob::IdentityIntentError| {
            ApiError::BadRequest(error.to_string()).into_response()
        })?;
    let result = state
        .mob_state
        .mob_adopt_member_identity_declaration(&mob_id, declaration)
        .await
        .map_err(|error| mob_rest_error(&error, ApiError::BadRequest))?;
    Ok(Json(result.to_wire()))
}

/// POST /mob/{id}/members/{agent_identity}/tool-convergence/resolve - resume
/// or cancel a blocked identity replacement under exact revision fences.
#[cfg(feature = "mob")]
async fn mob_resolve_identity_convergence_block(
    State(state): State<AppState>,
    Path((id, agent_identity)): Path<(String, String)>,
    Json(request): Json<RestResolveIdentityConvergenceBlockRequest>,
) -> Result<Json<meerkat_contracts::MobResolveIdentityConvergenceBlockResult>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let request_id = meerkat_mob::IdentityConvergenceResolutionId::new(request.request_id)
        .map_err(|error| ApiError::BadRequest(error.to_string()).into_response())?;
    let result = state
        .mob_state
        .mob_resolve_identity_convergence_block(
            &mob_id,
            meerkat_mob::ResolveIdentityConvergenceBlock {
                mob_id: mob_id.clone(),
                agent_identity: meerkat_mob::AgentIdentity::from(agent_identity.as_str()),
                request_id,
                expected_desired_revision: request.expected_desired_revision,
                observed_active_revision: request.observed_active_revision,
                convergence: request.convergence.into(),
            },
        )
        .await
        .map_err(|error| mob_rest_error(&error, ApiError::BadRequest))?;
    Ok(Json(
        meerkat_contracts::MobResolveIdentityConvergenceBlockResult {
            outcome: result.outcome.to_wire(),
            convergence: result.convergence.to_wire(),
        },
    ))
}

/// POST /mob/{id}/members/{agent_identity}/runs/{run_id}/stop - run-fenced
/// Stop of one exact mob member run. A stale run id is the `not_current`
/// receipt, never an error.
#[cfg(feature = "mob")]
async fn mob_stop_member_run(
    State(state): State<AppState>,
    Path((id, agent_identity, run_id)): Path<(String, String, String)>,
    Json(request): Json<meerkat_contracts::StopRunRequest>,
) -> Result<Json<meerkat_contracts::MobStopMemberRunResult>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let identity = meerkat_mob::AgentIdentity::from(agent_identity.as_str());
    let run_id = meerkat::surface::parse_wire_run_id(&run_id)
        .map_err(|message| ApiError::BadRequest(message).into_response())?;
    let receipt = match state
        .mob_state
        .mob_stop_member_run(&mob_id, identity, run_id, request.reason)
        .await
    {
        Ok(receipt) => receipt,
        Err(err) => {
            // Caller-addressable refusals keep a 4xx class; everything else is
            // an internal fault, never a 400.
            let fallback: fn(String) -> ApiError = match &err {
                meerkat_mob::MobError::MemberNotFound(_) => ApiError::NotFound,
                meerkat_mob::MobError::UnsupportedForMode { .. }
                | meerkat_mob::MobError::BridgeCommandRejected { .. } => ApiError::BadRequest,
                meerkat_mob::MobError::SessionError(
                    meerkat_core::service::SessionError::NotRunning { .. },
                ) => ApiError::Conflict,
                _ => ApiError::Internal,
            };
            return Err(mob_rest_error(&err, fallback));
        }
    };
    Ok(Json(meerkat_contracts::MobStopMemberRunResult {
        mob_id: id,
        agent_identity,
        receipt,
    }))
}

/// POST /mob/{id}/members/{agent_identity}/cancel — force-cancel in-flight turn.
#[cfg(feature = "mob")]
async fn mob_force_cancel(
    State(state): State<AppState>,
    Path((id, agent_identity)): Path<(String, String)>,
) -> Result<Json<Value>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let identity = meerkat_mob::AgentIdentity::from(agent_identity.as_str());
    state
        .mob_state
        .mob_force_cancel(&mob_id, identity)
        .await
        .map_err(|err| mob_rest_error(&err, ApiError::BadRequest))?;
    Ok(Json(json!({"cancelled": true})))
}

/// Phase 7 (§17.4, ADJ-P7-4): typed REST rendering for mob console errors.
/// `MobError::wire_detail()` (meerkat-mob owns the variant→code mapping)
/// classifies the four multi-host codes into
/// `ErrorCode::http_status()`-mapped wire errors with the BARE typed detail
/// struct as `details`; everything else is delegated to the route's exact
/// pre-existing fallback renderer.
#[cfg(feature = "mob")]
trait MobRestWireErrorSource: std::fmt::Display {
    fn mob_wire_detail(&self) -> Option<meerkat_contracts::wire::WireMobErrorDetail>;
    fn mob_wire_error_code(&self) -> Option<meerkat_contracts::ErrorCode> {
        self.mob_wire_detail().map(|detail| detail.code())
    }
    fn structured_data(&self) -> Option<Value>;
}

#[cfg(feature = "mob")]
impl MobRestWireErrorSource for meerkat_mob::MobError {
    fn mob_wire_detail(&self) -> Option<meerkat_contracts::wire::WireMobErrorDetail> {
        self.wire_detail()
    }

    fn structured_data(&self) -> Option<Value> {
        meerkat_mob::MobError::structured_data(self)
    }

    fn mob_wire_error_code(&self) -> Option<meerkat_contracts::ErrorCode> {
        self.wire_error_code()
    }
}

#[cfg(feature = "mob")]
impl MobRestWireErrorSource for meerkat_mob::MobRespawnError {
    fn mob_wire_detail(&self) -> Option<meerkat_contracts::wire::WireMobErrorDetail> {
        self.wire_detail()
    }

    fn structured_data(&self) -> Option<Value> {
        meerkat_mob::MobRespawnError::structured_data(self)
    }

    fn mob_wire_error_code(&self) -> Option<meerkat_contracts::ErrorCode> {
        self.wire_error_code()
    }
}

/// Bounded helper runs fail in two tiers: admission failures ARE mob errors
/// and keep their typed wire detail; post-admission turn/cleanup failures
/// have no wire-detail vocabulary yet and fall through to the route's
/// fallback renderer via the trait's `None` path.
#[cfg(feature = "mob")]
impl MobRestWireErrorSource for meerkat_mob::BoundedMemberRunError {
    fn mob_wire_detail(&self) -> Option<meerkat_contracts::wire::WireMobErrorDetail> {
        match self {
            meerkat_mob::BoundedMemberRunError::Admission(error) => error.wire_detail(),
            _ => None,
        }
    }

    fn structured_data(&self) -> Option<Value> {
        match self {
            meerkat_mob::BoundedMemberRunError::Admission(error) => {
                meerkat_mob::MobError::structured_data(error)
            }
            _ => None,
        }
    }

    fn mob_wire_error_code(&self) -> Option<meerkat_contracts::ErrorCode> {
        match self {
            meerkat_mob::BoundedMemberRunError::Admission(error) => error.wire_error_code(),
            _ => None,
        }
    }
}

#[cfg(feature = "mob")]
fn mob_rest_error<E>(err: &E, fallback: fn(String) -> ApiError) -> Response
where
    E: MobRestWireErrorSource,
{
    match err.mob_wire_detail() {
        Some(detail) => match detail.detail_value() {
            Ok(details) => {
                rest_wire_error_with_details(detail.code(), err.to_string(), Some(details))
            }
            // Fail closed: a detail that cannot serialize is an internal
            // fault, never silently downgraded to a status-only error.
            Err(serialize_error) => rest_wire_error(
                ErrorCode::InternalError,
                format!("failed to serialize mob error detail: {serialize_error}"),
            ),
        },
        None => {
            if let Some(code) = err.mob_wire_error_code() {
                return rest_wire_error_with_details(code, err.to_string(), err.structured_data());
            }
            let fallback_error = fallback(err.to_string());
            match (fallback_error, err.structured_data()) {
                (ApiError::BadRequest(message), Some(details)) => ApiError::BadRequestWithData {
                    message,
                    code: "BAD_REQUEST".to_string(),
                    details,
                }
                .into_response(),
                (ApiError::Internal(message), Some(details)) => ApiError::InternalWithData {
                    message,
                    code: "INTERNAL_ERROR".to_string(),
                    details,
                }
                .into_response(),
                (fallback_error, _) => fallback_error.into_response(),
            }
        }
    }
}

/// Query parameters for `GET /mob/{id}/members/{agent_identity}/history`.
#[cfg(feature = "mob")]
#[derive(Debug, Deserialize)]
struct MobMemberHistoryQuery {
    #[serde(default)]
    from_index: Option<u64>,
    #[serde(default)]
    limit: Option<u32>,
}

/// GET /mob/{id}/members/{agent_identity}/history — member transcript page
/// by identity (phase 7, SD-2: one shape local and remote; the wrapper is
/// the single envelope-assembly point for placement + provenance).
#[cfg(feature = "mob")]
async fn mob_member_history(
    State(state): State<AppState>,
    Path((id, agent_identity)): Path<(String, String)>,
    Query(query): Query<MobMemberHistoryQuery>,
) -> Result<Json<meerkat_contracts::wire::MobMemberHistoryResult>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let identity = meerkat_mob::AgentIdentity::from(agent_identity.as_str());
    let result = state
        .mob_state
        .mob_member_history(&mob_id, identity, query.from_index, query.limit)
        .await
        .map_err(|err| mob_rest_error(&err, ApiError::BadRequest))?;
    Ok(Json(result))
}

/// GET /mob/{id}/hosts — tracked member hosts with bind phase and declared
/// capabilities (phase 7, SD-2).
#[cfg(feature = "mob")]
async fn mob_hosts(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<meerkat_contracts::wire::MobHostsResult>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let result = state
        .mob_state
        .mob_hosts(&mob_id)
        .await
        .map_err(|err| mob_rest_error(&err, ApiError::BadRequest))?;
    Ok(Json(result))
}

/// GET /mob/{id}/route-installs — outstanding cross-host route-install
/// obligations (phase 7, SD-2).
#[cfg(feature = "mob")]
async fn mob_route_installs(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<meerkat_contracts::wire::MobRouteInstallsResult>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let result = state
        .mob_state
        .mob_route_installs(&mob_id)
        .await
        .map_err(|err| mob_rest_error(&err, ApiError::BadRequest))?;
    Ok(Json(result))
}

/// POST /mob/{id}/members/{agent_identity}/respawn — retire + respawn member.
#[cfg(feature = "mob")]
async fn mob_member_respawn(
    State(state): State<AppState>,
    Path((id, agent_identity)): Path<(String, String)>,
    body: Option<Json<Value>>,
) -> Result<Json<Value>, Response> {
    let mob_id = meerkat_mob::MobId::from(id.as_str());
    let identity = meerkat_mob::AgentIdentity::from(agent_identity.as_str());
    let initial_message = body
        .and_then(|Json(v)| v.get("initial_message").cloned())
        .map(serde_json::from_value::<ContentInput>)
        .transpose()
        .map_err(|e| {
            ApiError::BadRequest(format!("invalid initial_message: {e}")).into_response()
        })?;
    match state
        .mob_state
        .mob_respawn(&mob_id, identity, initial_message)
        .await
    {
        Ok(receipt) => Ok(Json(json!({
            "status": "completed",
            "receipt": receipt,
        }))),
        Err(meerkat_mob::MobRespawnError::TopologyRestoreFailed {
            receipt,
            failed_peer_ids,
        }) => Ok(Json(json!({
            "status": "topology_restore_failed",
            "receipt": receipt,
            "failed_peer_ids": failed_peer_ids.iter().map(std::string::ToString::to_string).collect::<Vec<_>>(),
        }))),
        Err(err) => Err(mob_rest_error(&err, ApiError::BadRequest)),
    }
}

/// Canonical comms send request body.
pub type CommsSendRequest = CommsSendParams;

/// Canonical comms peers request body.
#[derive(Debug, Deserialize)]
pub struct CommsPeersRequest {
    pub session_id: String,
}

/// POST /comms/send — dispatch a canonical comms command.
async fn comms_send(
    State(state): State<AppState>,
    Json(req): Json<CommsSendParams>,
) -> Result<Json<CommsSendResult>, ApiError> {
    let session_id = resolve_session_id_for_state(req.session_id(), &state)?;

    if state
        .session_service
        .comms_runtime(&session_id)
        .await
        .is_none()
    {
        // Comms sent as a dormant mob member wake it through its owner
        // first.
        let woken = match meerkat_core::session_owner_wake::SessionOwnerWakeRegistry::global()
            .wake(&session_id)
            .await
        {
            Some(Ok(meerkat_core::session_owner_wake::SessionOwnerWakeOutcome::Ready)) => true,
            Some(Err(error)) => return Err(create_session_error_to_api(error)),
            Some(Ok(_)) | None => false,
        };
        if !woken
            || state
                .session_service
                .comms_runtime(&session_id)
                .await
                .is_none()
        {
            return Err(ApiError::NotFound(format!(
                "Session not found or comms not enabled: {session_id}"
            )));
        }
    }

    let peer_name = req.peer_label();
    let cmd = req
        .into_command()
        .into_command(&session_id)
        .map_err(|err| ApiError::BadRequest(err.to_string()))?;

    match state.session_service.send_comms(&session_id, cmd).await {
        Some(Ok(receipt)) => Ok(Json(CommsSendResult::from(receipt))),
        Some(Err(e)) => Err(normalize_rest_comms_send_error(peer_name.as_deref(), &e)),
        None => Err(ApiError::NotFound(format!(
            "Session not found or comms not enabled: {session_id}"
        ))),
    }
}

/// A REST error carrying the typed `comms/send` error data RPC and MCP share.
fn typed_rest_comms_send_error(data: &CommsSendErrorData) -> ApiError {
    match serde_json::to_value(data) {
        Ok(details) => ApiError::InternalWithData {
            message: format!("{}: {}", data.code(), data.message()),
            code: data.code().to_string(),
            details,
        },
        Err(error) => ApiError::Internal(format!("failed to serialize comms error data: {error}")),
    }
}

fn normalize_rest_comms_send_error(
    peer_name: Option<&str>,
    error: &meerkat_core::comms::SendError,
) -> ApiError {
    match error {
        meerkat_core::comms::SendError::PeerNotFound(peer) => ApiError::InternalWithData {
            message: format!(
                "peer_not_found_or_not_trusted: peer '{peer}' is not found or not trusted"
            ),
            code: "peer_not_found_or_not_trusted".to_string(),
            details: json!({
                "code": "peer_not_found_or_not_trusted",
                "peer": peer,
                "message": format!("peer '{peer}' is not found or not trusted"),
            }),
        },
        meerkat_core::comms::SendError::PeerOffline => {
            let peer = peer_name.unwrap_or("<unknown>");
            ApiError::InternalWithData {
                message: format!(
                    "peer_unreachable: peer '{peer}' is unreachable: offline_or_no_ack"
                ),
                code: "peer_unreachable".to_string(),
                details: json!({
                    "code": "peer_unreachable",
                    "peer": peer,
                    "reason": "offline_or_no_ack",
                    "message": format!("peer '{peer}' is unreachable: offline_or_no_ack"),
                }),
            }
        }
        meerkat_core::comms::SendError::Transport(details) => {
            let peer = peer_name.unwrap_or("<unknown>");
            ApiError::InternalWithData {
                message: format!(
                    "peer_unreachable: peer '{peer}' is unreachable: transport_error ({details})"
                ),
                code: "peer_unreachable".to_string(),
                details: json!({
                    "code": "peer_unreachable",
                    "peer": peer,
                    "reason": "transport_error",
                    "message": format!("peer '{peer}' is unreachable: transport_error"),
                    "details": details,
                }),
            }
        }
        meerkat_core::comms::SendError::AdmissionDropped { reason } => {
            let peer = peer_name.unwrap_or("<unknown>");
            ApiError::InternalWithData {
                message: format!(
                    "peer_admission_dropped: peer '{peer}' rejected envelope at ingress: {}",
                    reason.as_code()
                ),
                code: "peer_admission_dropped".to_string(),
                details: json!({
                    "code": "peer_admission_dropped",
                    "peer": peer,
                    "reason": reason,
                    "message": format!(
                        "peer '{peer}' rejected envelope at ingress: {}",
                        reason.as_code()
                    ),
                }),
            }
        }
        meerkat_core::comms::SendError::DurableAdmissionRejected { envelope_id } => {
            typed_rest_comms_send_error(&CommsSendErrorData::peer_input_rejected(
                peer_name.unwrap_or("<unknown>"),
                *envelope_id,
            ))
        }
        // A seated member that was not woken: typed, not delivered, never
        // "not found". Nothing was handed off, so a retry cannot duplicate.
        meerkat_core::comms::SendError::PeerWakeRefused {
            peer,
            envelope_id,
            refusal,
        } => typed_rest_comms_send_error(&CommsSendErrorData::peer_wake_refused(
            peer_name.unwrap_or(peer.as_str()),
            *envelope_id,
            refusal,
        )),
        // An ambiguous delivery is NOT a failed send, and it must not arrive at
        // a caller under a code that says it was. The envelope may already be on
        // the receiver's queue and a later drain may still commit it, so the
        // caller's next safe move is to RECONCILE against durable work truth -
        // never to retry, which would duplicate. Folding this into
        // `send_failed` would tell every caller the opposite, and a
        // model-mediated caller reading the code or the prose will retry on the
        // word "failed". Carries the envelope id as the correlation evidence
        // reconciliation needs.
        meerkat_core::comms::SendError::AmbiguousDelivery {
            envelope_id,
            detail,
        } => typed_rest_comms_send_error(&CommsSendErrorData::ambiguous_delivery(
            *envelope_id,
            detail,
        )),
        other => ApiError::InternalWithData {
            message: format!("send_failed: {other}"),
            code: "send_failed".to_string(),
            details: json!({
                "code": "send_failed",
                "message": other.to_string(),
            }),
        },
    }
}

/// GET /comms/peers — list peers visible to a session's comms runtime.
async fn comms_peers(
    State(state): State<AppState>,
    axum::extract::Query(params): axum::extract::Query<CommsPeersRequest>,
) -> Result<Json<Value>, ApiError> {
    let session_id = resolve_session_id_for_state(&params.session_id, &state)?;

    let comms = state
        .session_service
        .comms_runtime(&session_id)
        .await
        .ok_or_else(|| {
            ApiError::NotFound(format!(
                "Session not found or comms not enabled: {session_id}"
            ))
        })?;

    Ok(Json(comms_peers_payload(comms.peers().await)))
}

fn comms_peers_payload(peers: Vec<meerkat_core::comms::PeerDirectoryEntry>) -> Value {
    json!(meerkat_contracts::CommsPeersResult::from_entries(&peers))
}

fn make_runtime_external_event_input(
    event_type: &str,
    payload: Value,
    blocks: Option<Vec<meerkat_contracts::WireContentBlock>>,
    idempotency_key: Option<meerkat_runtime::IdempotencyKey>,
) -> Result<meerkat_runtime::Input, ApiError> {
    if event_type.trim().is_empty() {
        return Err(ApiError::BadRequest(
            "event_type cannot be empty".to_string(),
        ));
    }

    let blocks = blocks
        .map(|blocks| {
            blocks
                .into_iter()
                .map(meerkat_core::types::ContentBlock::try_from)
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()
        .map_err(|message| ApiError::BadRequest(message.to_string()))?;

    Ok(meerkat_runtime::Input::ExternalEvent(
        meerkat_runtime::ExternalEventInput {
            objective_id: None,
            header: meerkat_runtime::InputHeader {
                ingress_context: None,
                retained_resume: None,
                authority_association: None,
                id: meerkat_core::lifecycle::InputId::new(),
                timestamp: chrono::Utc::now(),
                source: meerkat_runtime::InputOrigin::External {
                    source_name: event_type.to_string(),
                },
                durability: meerkat_runtime::InputDurability::Durable,
                visibility: meerkat_runtime::InputVisibility::default(),
                idempotency_key,
                supersession_key: None,
                correlation_id: None,
                requester: None,
            },
            event_type: event_type.to_string(),
            payload,
            handling_mode: meerkat_core::types::HandlingMode::Queue,
            render_metadata: None,
            blocks,
        },
    ))
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum RestSessionExternalEventEnvelope {
    GenericJson {
        event_type: String,
        payload: Value,
        #[serde(default)]
        blocks: Option<Vec<meerkat_contracts::WireContentBlock>>,
    },
    PeerResponseTerminal {},
}

/// The `/external-events` body: the event envelope plus the optional caller
/// idempotency key, which parameterizes admission and is not event content.
#[derive(Debug, Deserialize)]
struct RestSessionExternalEventBody {
    #[serde(default)]
    idempotency_key: Option<String>,
    #[serde(flatten)]
    event: RestSessionExternalEventEnvelope,
}

use meerkat_contracts::wire::RestPeerResponseTerminalRequest as RestPeerResponseTerminalBody;

/// Queue an external event into the runtime without waking an idle session.
///
/// Authentication is controlled by `RKAT_WEBHOOK_SECRET` env var:
/// - If not set: no authentication (suitable for localhost/dev)
/// - If set: requires `X-Webhook-Secret` header with matching value
async fn post_external_event(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(body): Json<RestSessionExternalEventBody>,
) -> Result<(StatusCode, Json<Value>), Response> {
    // Webhook auth resolved once at startup, stored in AppState.
    webhook::verify_webhook(&headers, &state.webhook_auth)
        .map_err(|msg| ApiError::Unauthorized(msg.to_string()).into_response())?;

    let session_id =
        resolve_session_id_for_state(&id, &state).map_err(IntoResponse::into_response)?;

    // The one canonical rule checks a caller key and stores it in the caller
    // namespace, shared with the RPC surface, apart from Core's own keys.
    let idempotency_key = body
        .idempotency_key
        .as_deref()
        .map(meerkat_runtime::IdempotencyKey::caller)
        .transpose()
        .map_err(|error| ApiError::BadRequest(error.to_string()).into_response())?;
    let input = match body.event {
        RestSessionExternalEventEnvelope::GenericJson {
            event_type,
            payload,
            blocks,
        } => make_runtime_external_event_input(&event_type, payload, blocks, idempotency_key),
        RestSessionExternalEventEnvelope::PeerResponseTerminal {} => Err(ApiError::BadRequest(
            "peer_response_terminal is reserved on /external-events; use /peer-response-terminal"
                .to_string(),
        )),
    }
    .map_err(IntoResponse::into_response)?;

    admit_runtime_input_via_webhook(
        &state,
        &session_id,
        input,
        WebhookAdmissionMode::WithoutWake,
    )
    .await
}

/// Admit a correlated terminal peer response through the typed runtime ingress.
async fn post_peer_response_terminal(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(body): Json<RestPeerResponseTerminalBody>,
) -> Result<(StatusCode, Json<Value>), Response> {
    webhook::verify_webhook(&headers, &state.webhook_auth)
        .map_err(|msg| ApiError::Unauthorized(msg.to_string()).into_response())?;

    let session_id =
        resolve_session_id_for_state(&id, &state).map_err(IntoResponse::into_response)?;

    let RestPeerResponseTerminalBody {
        peer_id,
        display_name,
        request_id,
        status,
        result,
    } = body;

    let input = meerkat_runtime::peer_response_terminal_input(
        peer_id,
        display_name,
        request_id,
        status,
        result,
    );

    admit_runtime_input_via_webhook(&state, &session_id, input, WebhookAdmissionMode::Wakeful).await
}

#[derive(Debug, Clone, Copy)]
enum WebhookAdmissionMode {
    /// Stage the input without waking an idle runtime. Used by generic
    /// external events that are explicitly "next turn boundary" work.
    WithoutWake,
    /// Admit normally, allowing the runtime policy to wake or steer. Used by
    /// terminal peer responses that may unblock live work.
    Wakeful,
}

/// Admit a webhook-originated runtime input and map the typed accept outcome
/// into the HTTP response shape shared by `/external-events` and
/// `/peer-response-terminal`.
async fn admit_runtime_input_via_webhook(
    state: &AppState,
    session_id: &SessionId,
    input: meerkat_runtime::Input,
    mode: WebhookAdmissionMode,
) -> Result<(StatusCode, Json<Value>), Response> {
    let outcome = match mode {
        WebhookAdmissionMode::WithoutWake => {
            if authoritative_session_archived_response(state, session_id).await? {
                if let Err(error) = cleanup_archived_session_runtime(state, session_id).await {
                    return Err((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error": format!("failed to clean up archived session runtime: {error}")})),
                    )
                        .into_response());
                }
                return Err((
                    StatusCode::NOT_FOUND,
                    Json(json!({"error": format!("session not found: {session_id}")})),
                )
                    .into_response());
            }
            state
                .runtime_adapter
                .accept_input_without_wake(session_id, input)
                .await
        }
        WebhookAdmissionMode::Wakeful => {
            let input_id = input.id().clone();
            let admission = match state
                .session_service
                .reserve_runtime_turn_admission(session_id)
                .await
            {
                Ok(admission) => admission,
                Err(err) => {
                    if authoritative_session_archived_response(state, session_id).await? {
                        if let Err(error) =
                            cleanup_archived_session_runtime(state, session_id).await
                        {
                            return Err((
                                StatusCode::INTERNAL_SERVER_ERROR,
                                Json(json!({"error": format!("failed to clean up archived session runtime: {error}")})),
                            )
                                .into_response());
                        }
                        return Err((
                            StatusCode::NOT_FOUND,
                            Json(json!({"error": format!("session not found: {session_id}")})),
                        )
                            .into_response());
                    }
                    return Err((
                        StatusCode::CONFLICT,
                        Json(json!({"error": err.to_string()})),
                    )
                        .into_response());
                }
            };
            insert_rest_runtime_pre_admission(
                &state.runtime_pre_admissions,
                session_id.clone(),
                input_id.clone(),
                admission,
            )
            .await
            .map_err(|err| {
                (
                    StatusCode::CONFLICT,
                    Json(json!({"error": err.to_string()})),
                )
                    .into_response()
            })?;
            let mut pre_admission_registration = Some(RestRuntimePreAdmissionRegistration::new(
                state.runtime_pre_admissions.clone(),
                session_id.clone(),
                input_id.clone(),
            ));

            if authoritative_session_archived_response(state, session_id).await? {
                discard_rest_runtime_pre_admission(
                    &state.runtime_pre_admissions,
                    session_id,
                    &input_id,
                )
                .await;
                if let Some(registration) = pre_admission_registration.take() {
                    registration.disarm();
                }
                if let Err(error) = cleanup_archived_session_runtime(state, session_id).await {
                    return Err((
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(json!({"error": format!("failed to clean up archived session runtime: {error}")})),
                    )
                        .into_response());
                }
                return Err((
                    StatusCode::NOT_FOUND,
                    Json(json!({"error": format!("session not found: {session_id}")})),
                )
                    .into_response());
            }
            let runtime_registration_lock = rest_runtime_registration_lock(state, session_id);
            let runtime_registration_guard = runtime_registration_lock.mutex().lock().await;
            let runtime_was_registered = state.runtime_adapter.contains_session(session_id).await;
            if let Err(error) =
                prepare_rest_session_runtime_executor_locked(state, session_id, &input_id).await
            {
                discard_rest_runtime_pre_admission(
                    &state.runtime_pre_admissions,
                    session_id,
                    &input_id,
                )
                .await;
                if let Some(registration) = pre_admission_registration.take() {
                    registration.disarm();
                }
                let error = unregister_rest_runtime_after_api_error_locked(
                    state,
                    session_id,
                    runtime_was_registered,
                    runtime_executor_attach_error_to_api(error),
                )
                .await;
                drop(runtime_registration_guard);
                drop(runtime_registration_lock);
                return Err(error.into_response());
            }

            let result = match state
                .runtime_adapter
                .accept_input_with_completion(session_id, input)
                .await
            {
                Ok((outcome, handle)) => {
                    let cleanup_result = match (&outcome, handle) {
                        (
                            meerkat_runtime::AcceptOutcome::Accepted {
                                input_id: accepted_input_id,
                                ..
                            },
                            Some(handle),
                        ) => {
                            if let Some(registration) = pre_admission_registration.as_mut() {
                                registration.track_input_id(accepted_input_id.clone());
                            }
                            // Detached: the cleanup outlives this request.
                            drop(spawn_rest_runtime_pre_admission_rekey_and_cleanup(
                                state.clone(),
                                session_id.clone(),
                                input_id.clone(),
                                accepted_input_id.clone(),
                                handle,
                            ));
                            if let Some(registration) = pre_admission_registration.take() {
                                registration.disarm();
                            }
                            Ok(())
                        }
                        (
                            meerkat_runtime::AcceptOutcome::Accepted {
                                input_id: accepted_input_id,
                                ..
                            },
                            None,
                        ) => {
                            if let Some(registration) = pre_admission_registration.as_mut() {
                                registration.track_input_id(accepted_input_id.clone());
                            }
                            discard_rest_runtime_pre_admission(
                                &state.runtime_pre_admissions,
                                session_id,
                                &input_id,
                            )
                            .await;
                            discard_rest_runtime_pre_admission(
                                &state.runtime_pre_admissions,
                                session_id,
                                accepted_input_id,
                            )
                            .await;
                            if let Some(registration) = pre_admission_registration.take() {
                                registration.disarm();
                            }
                            unregister_rest_runtime_if_new_idle_locked(
                                state,
                                session_id,
                                runtime_was_registered,
                            )
                            .await
                        }
                        _ => {
                            discard_rest_runtime_pre_admission(
                                &state.runtime_pre_admissions,
                                session_id,
                                &input_id,
                            )
                            .await;
                            if let Some(registration) = pre_admission_registration.take() {
                                registration.disarm();
                            }
                            unregister_rest_runtime_if_new_idle_locked(
                                state,
                                session_id,
                                runtime_was_registered,
                            )
                            .await
                        }
                    };
                    cleanup_result.map(|()| outcome)
                }
                Err(err) => {
                    discard_rest_runtime_pre_admission(
                        &state.runtime_pre_admissions,
                        session_id,
                        &input_id,
                    )
                    .await;
                    if let Some(registration) = pre_admission_registration.take() {
                        registration.disarm();
                    }
                    match unregister_rest_runtime_if_new_idle_locked(
                        state,
                        session_id,
                        runtime_was_registered,
                    )
                    .await
                    {
                        Ok(()) => Err(err),
                        Err(cleanup) => Err(combine_runtime_cleanup_errors(
                            err,
                            cleanup,
                            session_id,
                            "unregister newly prepared REST runtime",
                        )),
                    }
                }
            };
            drop(runtime_registration_guard);
            drop(runtime_registration_lock);
            result
        }
    };

    match outcome {
        Ok(meerkat_runtime::AcceptOutcome::Accepted { .. })
        | Ok(meerkat_runtime::AcceptOutcome::Deduplicated { .. }) => {
            Ok((StatusCode::ACCEPTED, Json(json!({"queued": true}))))
        }
        Ok(meerkat_runtime::AcceptOutcome::Rejected { reason }) => {
            Err((StatusCode::CONFLICT, Json(json!({"error": reason}))).into_response())
        }
        Ok(outcome) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "error": format!("unexpected runtime accept outcome: {outcome:?}"),
            })),
        )
            .into_response()),
        Err(meerkat_runtime::RuntimeDriverError::NotReady { state }) => Err((
            StatusCode::CONFLICT,
            Json(json!({
                "error": format!("runtime not accepting input while in state: {state}"),
            })),
        )
            .into_response()),
        // The caller reused a key for other content: typed, naming the input
        // the key is bound to.
        Err(meerkat_runtime::RuntimeDriverError::InputIdempotencyConflict { existing_id }) => {
            Err((
                StatusCode::CONFLICT,
                Json(json!({
                    "error": format!(
                        "input idempotency conflicts with existing input {existing_id}"
                    ),
                    "code": "INPUT_IDEMPOTENCY_CONFLICT",
                    "existing_id": existing_id.to_string(),
                })),
            )
                .into_response())
        }
        Err(err) => Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"error": err.to_string()})),
        )
            .into_response()),
    }
}

/// List skills with provenance information.
async fn list_skills(
    State(state): State<AppState>,
) -> Result<Json<meerkat_contracts::SkillListResponse>, ApiError> {
    let runtime = state
        .skill_runtime
        .as_ref()
        .ok_or_else(|| ApiError::NotFound("skills not enabled".into()))?;

    let entries = runtime
        .list_all_with_provenance(&meerkat_core::skills::SkillFilter::default())
        .await
        .map_err(|e| ApiError::Internal(format!("skill list failed: {e}")))?;

    let wire: Vec<meerkat_contracts::SkillEntry> =
        entries.iter().map(skill_entry).collect::<Result<_, _>>()?;
    Ok(Json(meerkat_contracts::SkillListResponse { skills: wire }))
}

fn skill_source_provenance(
    identity: meerkat_core::skills::SourceIdentityRecord,
) -> meerkat_contracts::SkillSourceProvenance {
    meerkat_contracts::SkillSourceProvenance { identity }
}

fn skill_entry(
    e: &meerkat_core::skills::SkillIntrospectionEntry,
) -> Result<meerkat_contracts::SkillEntry, ApiError> {
    let source_identity = e.source_identity.clone().ok_or_else(|| {
        ApiError::Internal(format!(
            "skill {} missing typed source identity",
            e.descriptor.key
        ))
    })?;
    Ok(meerkat_contracts::SkillEntry {
        key: e.descriptor.key.clone(),
        name: e.descriptor.name.clone(),
        description: e.descriptor.description.clone(),
        scope: e.descriptor.scope,
        source: skill_source_provenance(source_identity),
        is_active: e.is_active,
        shadowed_by: e.shadowed_by_identity.clone().map(skill_source_provenance),
    })
}

/// Get runtime capabilities with status resolved against config.
async fn get_capabilities(
    State(state): State<AppState>,
) -> Result<Json<meerkat_contracts::CapabilitiesResponse>, ApiError> {
    // Compose the realm chain so a capability gated on an inherited (ancestor-
    // realm) config field reports the same status as the other surfaces.
    let config = effective_config_for_state(&state)
        .await
        .map_err(|e| ApiError::Configuration(e.to_string()))?;
    Ok(Json(meerkat::surface::build_capabilities_response(&config)))
}

/// Which optional feature gates a catalogued REST path.
///
/// The axum `router()` registers `/mob/*` behind `#[cfg(feature = "mob")]`,
/// `/sessions/{id}/mcp/*` behind `#[cfg(feature = "mcp")]`, and the schedule
/// families track the `schedule` feature. Host-info advertisement must mirror
/// the same gate set so a feature-disabled build does not advertise routes the
/// router never registered. Classification is fail-closed: a path that does not
/// match a known feature family is `Always` (unconditionally advertised), and
/// any future feature-owned family must be added here explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RestPathFeature {
    Always,
    Mob,
    Mcp,
    Schedule,
}

impl RestPathFeature {
    fn classify(path: &str) -> Self {
        if path == "/mob" || path.starts_with("/mob/") {
            RestPathFeature::Mob
        } else if path.contains("/mcp/") {
            RestPathFeature::Mcp
        } else if path == "/schedule"
            || path.starts_with("/schedule/")
            || path == "/schedules"
            || path.starts_with("/schedules/")
        {
            RestPathFeature::Schedule
        } else {
            RestPathFeature::Always
        }
    }

    /// Whether this path family is enabled given the cfg-gated option set.
    fn is_enabled(self, options: &meerkat::surface::RuntimeHostSurfaceOptions) -> bool {
        match self {
            RestPathFeature::Always => true,
            RestPathFeature::Mob => options.mobs,
            RestPathFeature::Mcp => options.mcp_live,
            RestPathFeature::Schedule => options.schedules,
        }
    }
}

fn rest_runtime_host_surface_options(
    state: &AppState,
) -> meerkat::surface::RuntimeHostSurfaceOptions {
    let mut options = meerkat::surface::RuntimeHostSurfaceOptions::process(
        "meerkat-rest",
        env!("CARGO_PKG_VERSION"),
    );
    options.runtime_backed_sessions = true;
    options.mobs = cfg!(feature = "mob");
    options.multi_host_mobs = cfg!(feature = "mob");
    options.mcp_live = cfg!(feature = "mcp");
    options.comms = cfg!(feature = "comms");
    options.blobs = true;
    // Artifact records currently have a JSON-RPC surface and may reference REST
    // blob transport, but REST does not yet expose artifact/* routes.
    options.artifacts = false;
    options.session_events = true;
    options.session_streams = true;
    options.schedules = cfg!(feature = "schedule");
    // Skills availability is owned by the runtime capability seam (the
    // resolved skill runtime), mirroring the RPC initialize pattern — never
    // a hardcoded `true` that diverges when `config.skills.enabled = false`.
    options.skills = state.skill_runtime.is_some();
    options.approvals = false;
    options.rest_base_url = Some(format!("http://{}:{}", state.rest_host, state.rest_port));
    // Derive advertised paths from the SAME cfg-gated option set the axum
    // router uses: filter the static catalog so feature-disabled builds omit
    // the mob/mcp/schedule routes they never register.
    options.rest_paths = meerkat_contracts::rest_path_catalog()
        .into_iter()
        .filter(|path| RestPathFeature::classify(path.path).is_enabled(&options))
        .map(|path| path.path.to_string())
        .collect();
    options
}

/// A session-population probe's answer, as a health observation.
///
/// `None` from the probe means the session registry was not readable, not that
/// the count was zero. Deliberately mirrors
/// `meerkat_rpc::handlers::runtime_host::observed_session_population`, which
/// carries the full argument for why the two must not share a representation
/// and is pinned arm by arm there. The duplication is two surfaces reading the
/// same machine accessors through their own crates; if a third appears, hoist
/// this into `meerkat::surface` beside the observation type.
fn rest_observed_session_population(
    count: Option<usize>,
) -> meerkat::surface::RuntimeHealthObservation {
    match count {
        Some(0) => meerkat::surface::RuntimeHealthObservation::Measured(
            meerkat_contracts::RuntimeHostHealthStatus::Ok,
        ),
        Some(_) => meerkat::surface::RuntimeHealthObservation::Measured(
            meerkat_contracts::RuntimeHostHealthStatus::Degraded,
        ),
        None => meerkat::surface::RuntimeHealthObservation::Unreadable,
    }
}

/// What THIS surface's probes established about runtime host health.
///
/// REST reads the four session dimensions straight off the `MeerkatMachine`
/// it already holds; all four accessors are synchronous non-blocking reads,
/// so a health scrape cannot park behind the wedge it is trying to report.
///
/// `jobs` is not probed here. REST holds no `DetachedJobService`, so it is
/// published as `unmeasured:jobs`: a coverage statement in the payload rather
/// than a fault claim, and out of the `status` rollup because no probe exists
/// to clear it and a permanently amber endpoint is a muted one. Wiring the job
/// probe into REST is the way to move that key, not deleting it.
fn rest_runtime_health(state: &AppState) -> meerkat_contracts::RuntimeHostHealth {
    meerkat::surface::build_runtime_host_health_from_observations([
        (
            "session_durability".to_string(),
            rest_observed_session_population(state.runtime_adapter.reload_required_session_count()),
        ),
        (
            "session_runtime_loop".to_string(),
            rest_observed_session_population(
                state.runtime_adapter.dead_runtime_loop_session_count(),
            ),
        ),
        (
            "session_run_start".to_string(),
            rest_observed_session_population(
                state.runtime_adapter.overdue_run_start_session_count(),
            ),
        ),
        (
            "session_liveness".to_string(),
            rest_observed_session_population(
                state.runtime_adapter.parked_queued_input_session_count(),
            ),
        ),
        // Outside the declared dimensions: published as an extra observation
        // and rolled up like any other.
        (
            "session_run_settlement".to_string(),
            rest_observed_session_population(state.runtime_adapter.unsettled_run_session_count()),
        ),
    ])
}

async fn get_runtime_host_info(
    State(state): State<AppState>,
) -> Json<meerkat_contracts::RuntimeHostInfo> {
    let options = rest_runtime_host_surface_options(&state);
    let metadata = state.config_store.metadata();
    let metadata = metadata
        .as_ref()
        .map(meerkat::surface::RuntimeHostMetadataProjection::from);
    let mut info = meerkat::surface::build_runtime_host_info(
        &options,
        metadata.as_ref(),
        state.context_root.clone(),
    );
    // `build_runtime_host_info` is a pure projection over surface options and
    // config metadata: it holds no runtime and can observe no health dimension,
    // so the rollup it embeds is the probed-nothing one. A surface that CAN
    // probe owes the payload what it actually measured, and this one can. The
    // equality with `GET /runtime/health` is pinned by
    // `test_runtime_host_routes_report_read_only_projection`.
    info.health = rest_runtime_health(&state);
    Json(info)
}

async fn get_runtime_capabilities(
    State(state): State<AppState>,
) -> Json<meerkat_contracts::RuntimeHostCapabilities> {
    let options = rest_runtime_host_surface_options(&state);
    Json(meerkat::surface::build_runtime_host_capabilities(&options))
}

async fn get_runtime_health(
    State(state): State<AppState>,
) -> Json<meerkat_contracts::RuntimeHostHealth> {
    Json(rest_runtime_health(&state))
}

/// Get the effective model catalog for the current config.
async fn get_models_catalog(
    State(state): State<AppState>,
) -> Result<Json<meerkat_contracts::ModelsCatalogResponse>, ApiError> {
    // Compose the realm chain so an inherited (ancestor-realm) self-hosted alias
    // or per-provider default model is listed identically to the CLI `models`
    // output (interchangeable surfaces) and matches what a session build resolves.
    let config = effective_config_for_state(&state)
        .await
        .map_err(|e| ApiError::Configuration(e.to_string()))?;
    let response = meerkat::surface::build_models_catalog_response(&config)
        .map_err(|e| ApiError::Configuration(e.to_string()))?;
    Ok(Json(response))
}

/// Replace-config request — canonical wire contract (K20).
use meerkat_contracts::wire::RestSetConfigRequest as SetConfigRequest;

/// Merge-patch config request — canonical wire contract (K20).
use meerkat_contracts::wire::RestPatchConfigRequest as PatchConfigRequest;

async fn get_config(State(state): State<AppState>) -> Result<Json<ConfigEnvelope>, ApiError> {
    let snapshot = state
        .config_runtime
        .get()
        .await
        .map_err(config_runtime_err_to_api)?;
    Ok(Json(ConfigEnvelope::from_snapshot(
        snapshot,
        if state.expose_paths {
            ConfigEnvelopePolicy::Diagnostic
        } else {
            ConfigEnvelopePolicy::Public
        },
    )))
}

/// Replace the current config
async fn set_config(
    State(state): State<AppState>,
    Json(req): Json<SetConfigRequest>,
) -> Result<Json<ConfigEnvelope>, ApiError> {
    let (config, expected_generation) = match req {
        SetConfigRequest::Wrapped {
            config,
            expected_generation,
        } => (config, expected_generation),
        SetConfigRequest::Direct(config) => (config, None),
    };
    // The document the write would commit: a marker the request carries in
    // place of a stored secret value is the stored value here. The request
    // is committed as it was sent: the write resolves it again under its
    // own custody.
    let resolved = state
        .config_runtime
        .set_preview(&config)
        .await
        .map_err(config_runtime_err_to_api)?;
    validate_config_for_commit_with_roots(
        &resolved,
        state.context_root.as_deref(),
        state.user_config_root.as_deref(),
    )?;
    let snapshot = state
        .config_runtime
        .set(config, expected_generation)
        .await
        .map_err(config_runtime_err_to_api)?;
    Ok(Json(ConfigEnvelope::from_snapshot(
        snapshot,
        if state.expose_paths {
            ConfigEnvelopePolicy::Diagnostic
        } else {
            ConfigEnvelopePolicy::Public
        },
    )))
}

/// Patch the current config using a JSON merge patch
async fn patch_config(
    State(state): State<AppState>,
    Json(req): Json<PatchConfigRequest>,
) -> Result<Json<ConfigEnvelope>, ApiError> {
    let (delta, expected_generation) = match req {
        PatchConfigRequest::Wrapped {
            patch,
            expected_generation,
        } => (patch, expected_generation),
        PatchConfigRequest::Direct(patch) => (patch, None),
    };
    let preview = apply_patch_preview(&state, &delta).await?;
    validate_config_for_commit_with_roots(
        &preview,
        state.context_root.as_deref(),
        state.user_config_root.as_deref(),
    )?;
    let snapshot = state
        .config_runtime
        .patch(ConfigDelta(delta), expected_generation)
        .await
        .map_err(config_runtime_err_to_api)?;
    Ok(Json(ConfigEnvelope::from_snapshot(
        snapshot,
        if state.expose_paths {
            ConfigEnvelopePolicy::Diagnostic
        } else {
            ConfigEnvelopePolicy::Public
        },
    )))
}

fn config_runtime_err_to_api(err: meerkat_core::ConfigRuntimeError) -> ApiError {
    match err {
        meerkat_core::ConfigRuntimeError::GenerationConflict { expected, current } => {
            ApiError::BadRequest(format!(
                "Generation conflict: expected {expected}, current {current}"
            ))
        }
        // A held or unusable admission fence: the write did not start and
        // wrote nothing; typed, never a server error.
        error @ meerkat_core::ConfigRuntimeError::AdmissionInProgress => {
            ApiError::AdmissionInProgress(error.to_string())
        }
        error @ meerkat_core::ConfigRuntimeError::AdmissionFenceUnavailable(_) => {
            ApiError::AdmissionFenceUnavailable(error.to_string())
        }
        // The store refused the caller's candidate config (a new or changed
        // realm MCP server with an environment reference, or an invalid
        // written config); document and store failures stay server errors.
        meerkat_core::ConfigRuntimeError::Config(
            error @ (meerkat_core::ConfigError::RealmMcpServerEnvReference(_)
            | meerkat_core::ConfigError::Validation(_)),
        ) => ApiError::BadRequest(format!("Invalid config: {error}")),
        // An ordinary config write is not administration of a section the
        // host administers in the document itself; nothing was written. The
        // refusal keeps its typed discriminator, as on JSON-RPC and MCP.
        meerkat_core::ConfigRuntimeError::Config(error)
            if error.administered_section().is_some() =>
        {
            let refusal = match error.administered_section() {
                Some(meerkat_core::AdministeredSection::Confinement) => {
                    meerkat_contracts::wire::WireConfigWriteRefusal::ConfinementAdministrationRequired
                }
                _ => meerkat_contracts::wire::WireConfigWriteRefusal::GovernanceAdministrationRequired,
            };
            match serde_json::to_value(refusal) {
                Ok(details) => ApiError::BadRequestWithData {
                    message: error.to_string(),
                    code: "CONFIG_WRITE_REFUSED".to_string(),
                    details,
                },
                Err(serialize_error) => ApiError::Internal(format!(
                    "failed to serialize config refusal details: {serialize_error}"
                )),
            }
        }
        other => ApiError::Configuration(other.to_string()),
    }
}

/// Compose the active realm chain over the durable head config — the effective
/// config every model-resolution / validation read path must use so an inherited
/// (ancestor-realm) self-hosted alias, default model, or capability is visible,
/// matching the agent build path (`FactoryAgentBuilder::resolve_config`). The
/// `config get/set` path keeps reading the RAW head store (read/write split).
/// Fail-closed: a compose error is a typed fault, never the raw head.
async fn effective_config_for_state(state: &AppState) -> Result<Config, meerkat_core::ConfigError> {
    // Head = the raw head store (the same head the agent BUILD path composes over
    // via FactoryAgentBuilder::new_with_config_store), so model resolution /
    // listings match what a session build sees and a head-store fault propagates.
    let head = state.config_store.get().await?;
    meerkat_core::EffectiveConfigReader::new(Arc::clone(&state.realm_config_source))
        .effective_config_over_head(&state.realm, head)
        .await
}

fn validate_config_for_commit_with_roots(
    config: &Config,
    _context_root: Option<&std::path::Path>,
    _user_root: Option<&std::path::Path>,
) -> Result<(), ApiError> {
    config
        .validate(meerkat_models::canonical())
        .map_err(|e| ApiError::BadRequest(format!("Invalid config: {e}")))?;
    config
        .skills
        .build_source_identity_registry()
        .map_err(|e| ApiError::BadRequest(format!("Invalid skills source-identity config: {e}")))?;
    Ok(())
}

async fn apply_patch_preview(state: &AppState, patch: &Value) -> Result<Config, ApiError> {
    // Single owner of patch semantics: meerkat-core. The preview is what the
    // store's patch commits (the delta merges onto the persisted document).
    state
        .config_runtime
        .patch_preview(&ConfigDelta(patch.clone()))
        .await
        .map_err(|err| match err {
            meerkat_core::ConfigRuntimeError::Config(
                error @ meerkat_core::config::ConfigError::Json(_),
            ) => ApiError::BadRequest(format!("Invalid patch: {error}")),
            other => config_runtime_err_to_api(other),
        })
}

/// Spawn a task that forwards events from an mpsc receiver to the broadcast channel,
/// optionally logging verbose events. Returns the join handle.
fn spawn_event_forwarder(
    mut event_rx: mpsc::Receiver<EventEnvelope<AgentEvent>>,
    broadcast_tx: broadcast::Sender<SessionEvent>,
    session_id: SessionId,
    verbose: bool,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(event) = event_rx.recv().await {
            if verbose && let Some(line) = format_verbose_event(&event.payload) {
                tracing::info!("{}", line);
            }
            let _ = broadcast_tx.send(SessionEvent {
                session_id: session_id.clone(),
                event,
            });
        }
    })
}

async fn drain_event_forwarder(session_id: &SessionId, forwarder: tokio::task::JoinHandle<()>) {
    if tokio::time::timeout(std::time::Duration::from_millis(500), forwarder)
        .await
        .is_err()
    {
        tracing::debug!(
            session_id = %session_id,
            "event forwarder still draining after timeout; detaching task"
        );
    }
}

/// Convert a `RunResult` into a `SessionResponse` (via contracts `From` impl).
fn run_result_to_response(
    result: meerkat_core::types::RunResult,
    realm: &meerkat_core::RealmId,
) -> SessionResponse {
    let mut response: SessionResponse = result.into();
    response.session_ref = Some(format_session_ref(realm, &response.session_id));
    response
}

fn callback_pending_api_error(
    session_id: &SessionId,
    realm: &meerkat_core::RealmId,
    tool_use_id: String,
    tool_name: String,
    args: Value,
    dedupe_key: Option<meerkat_core::ToolCallDedupeKey>,
    session_created: bool,
) -> ApiError {
    callback_batch_pending_api_error(
        session_id,
        realm,
        vec![meerkat_core::error::PendingCallbackToolCall {
            tool_use_id,
            tool_name,
            args,
            settlement_failures: Vec::new(),
            dedupe_key,
        }],
        session_created,
    )
}

fn callback_batch_pending_api_error(
    session_id: &SessionId,
    realm: &meerkat_core::RealmId,
    pending_tool_calls: Vec<meerkat_core::error::PendingCallbackToolCall>,
    session_created: bool,
) -> ApiError {
    let first = pending_tool_calls.first();
    let tool_name = first
        .map(|call| call.tool_name.clone())
        .unwrap_or_else(|| "callback_batch".to_string());
    let args = first.map(|call| call.args.clone()).unwrap_or(Value::Null);
    ApiError::InternalWithData {
        message: format!("callback pending for tool '{tool_name}'"),
        code: "CALLBACK_PENDING".to_string(),
        details: json!({
            "session_id": session_id.to_string(),
            "session_ref": format_session_ref(realm, session_id),
            "session_created": session_created,
            "resumable": true,
            "tool_name": tool_name,
            "args": args,
            "pending_tool_calls": pending_tool_calls,
        }),
    }
}

fn session_created_with_turn_failure_api_error(
    message: String,
    session_id: &SessionId,
    realm: &meerkat_core::RealmId,
    turn_error_code: Option<String>,
    turn_error_details: Option<Value>,
) -> ApiError {
    let mut details = serde_json::Map::new();
    details.insert("session_id".to_string(), json!(session_id.to_string()));
    details.insert(
        "session_ref".to_string(),
        json!(format_session_ref(realm, session_id)),
    );
    details.insert("session_created".to_string(), json!(true));
    details.insert("resumable".to_string(), json!(true));

    if let Some(turn_error_code) = turn_error_code {
        details.insert("turn_error_code".to_string(), json!(turn_error_code));
    }
    if let Some(turn_error_details) = turn_error_details {
        if let Some(error) = turn_error_details.get("error") {
            details.insert("error".to_string(), error.clone());
        }
        details.insert("turn_error_details".to_string(), turn_error_details);
    }

    ApiError::InternalWithData {
        message,
        code: "SESSION_CREATED_WITH_TURN_FAILURE".to_string(),
        details: Value::Object(details),
    }
}

fn completion_outcome_to_api_result(
    outcome: meerkat_runtime::completion::CompletionOutcome,
    session_id: &SessionId,
    realm: &meerkat_core::RealmId,
    session_created: bool,
) -> Result<meerkat_core::types::RunResult, ApiError> {
    match outcome {
        meerkat_runtime::completion::CompletionOutcome::Completed(run_result) => Ok(*run_result),
        meerkat_runtime::completion::CompletionOutcome::CompletedWithoutResult => Err(
            ApiError::Internal("turn completed without result".to_string()),
        ),
        meerkat_runtime::completion::CompletionOutcome::CallbackPending {
            tool_use_id,
            tool_name,
            args,
            dedupe_key,
        } => Err(callback_pending_api_error(
            session_id,
            realm,
            tool_use_id,
            tool_name,
            args,
            dedupe_key,
            session_created,
        )),
        meerkat_runtime::completion::CompletionOutcome::CallbackBatchPending {
            pending_tool_calls,
        } => Err(callback_batch_pending_api_error(
            session_id,
            realm,
            pending_tool_calls,
            session_created,
        )),
        meerkat_runtime::completion::CompletionOutcome::Cancelled => {
            Err(ApiError::RequestCancelled { details: None })
        }
        meerkat_runtime::completion::CompletionOutcome::Abandoned { reason, error } => {
            if let Some(refused) =
                reasoning_effort_refused_turn_api_error(&error, session_id, realm, session_created)
            {
                return Err(refused);
            }
            let message = format!("turn abandoned: {reason}");
            if session_created {
                Err(session_created_with_turn_failure_api_error(
                    message, session_id, realm, None, None,
                ))
            } else {
                Err(ApiError::Internal(message))
            }
        }
        meerkat_runtime::completion::CompletionOutcome::AbandonedWithError { reason, error } => {
            if let Some(refused) =
                reasoning_effort_refused_turn_api_error(&error, session_id, realm, session_created)
            {
                return Err(refused);
            }
            let message = format!("turn abandoned: {reason}");
            let details = json!({
                "error": error,
            });
            if session_created {
                Err(session_created_with_turn_failure_api_error(
                    message,
                    session_id,
                    realm,
                    Some("TURN_ABANDONED".to_string()),
                    Some(details),
                ))
            } else {
                Err(ApiError::InternalWithData {
                    message,
                    code: "TURN_ABANDONED".to_string(),
                    details,
                })
            }
        }
        meerkat_runtime::completion::CompletionOutcome::CompletedWithFinalizationFailure {
            error,
        } => {
            // Finalization (durable commit) failed: the run is not durably
            // terminal. Surface ONLY the typed error — never the (non-durable)
            // run_result/structured_output, which would be a false success.
            Err(ApiError::InternalWithData {
                message: error
                    .detail
                    .clone()
                    .unwrap_or_else(|| "turn finalization failed".to_string()),
                code: "TURN_FINALIZATION_FAILED".to_string(),
                details: json!({
                    "error": error,
                }),
            })
        }
        meerkat_runtime::completion::CompletionOutcome::RuntimeTerminated { reason, .. } => {
            Err(ApiError::Internal(format!("runtime terminated: {reason}")))
        }
        // Not a result and not a failure to retry: the run that consumed the
        // input may have acted on it, so the input must not be resubmitted.
        meerkat_runtime::completion::CompletionOutcome::OutcomeUnknown { run_id } => {
            Err(ApiError::InternalWithData {
                message: format!(
                    "outcome unknown: run {run_id} consumed the input without a receipt; do not \
                     resubmit it"
                ),
                code: "TURN_OUTCOME_UNKNOWN".to_string(),
                details: json!({
                    "run_id": run_id.to_string(),
                    "resumable": false,
                }),
            })
        }
    }
}

async fn completion_wait_error_to_api_error(
    state: &AppState,
    error: meerkat_runtime::completion::CompletionWaitError,
    session_id: &SessionId,
    input_id: Option<&meerkat_core::lifecycle::InputId>,
    realm: &meerkat_core::RealmId,
    session_created: bool,
) -> ApiError {
    // Not a waiter failure: the input completed and its cleanup ran.
    if error.is_disclosure_refused() {
        return ApiError::ResultDisclosureRefused(format!(
            "session {}: {error}",
            format_session_ref(realm, session_id)
        ));
    }
    match state
        .runtime_adapter
        .resolve_runtime_completion_wait_failure(session_id, &error)
        .await
    {
        Ok(authority) => runtime_completion_wait_failure_api_error(
            &error,
            authority,
            session_id,
            input_id,
            realm,
            session_created,
        ),
        Err(authority_error) => ApiError::InternalWithData {
            message: format!(
                "runtime completion waiter failed without generated failure authority: {error}"
            ),
            code: "RUNTIME_COMPLETION_WAIT_FAILURE_AUTHORITY_UNAVAILABLE".to_string(),
            details: json!({
                "session_id": session_id.to_string(),
                "session_ref": format_session_ref(realm, session_id),
                "session_created": session_created,
                "authority_error": authority_error.to_string(),
            }),
        },
    }
}

/// The REST answer of a waiter failure, from its generated resolution.
///
/// An internal failure answers `500` with the generated reason's code and
/// whether the input is resumable. A session that is not running the input
/// answers `409` `SESSION_NOT_RUNNING`: a graceful stop kept the input
/// durably queued for the session's next start, or a store fence gap kept it
/// queued until the store's fence is re-acquired, and `details` names the
/// input, the stop's (or the gap's) time and `kind` and `reason`
/// `requeued_across_stop`. It is no retryable unavailability: do not
/// resubmit such an input; the same idempotency key re-attaches to it.
fn runtime_completion_wait_failure_api_error(
    error: &meerkat_runtime::completion::CompletionWaitError,
    authority: meerkat_runtime::meerkat_machine::RuntimeCompletionWaitFailureAuthority,
    session_id: &SessionId,
    input_id: Option<&meerkat_core::lifecycle::InputId>,
    realm: &meerkat_core::RealmId,
    session_created: bool,
) -> ApiError {
    match authority.public_error_class {
        meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionWaitFailurePublicErrorClass::InternalError => {
            ApiError::InternalWithData {
                message: format!("runtime completion waiter failed: {error}"),
                code: runtime_completion_wait_failure_api_code(authority.public_reason)
                    .to_string(),
                details: json!({
                    "session_id": session_id.to_string(),
                    "session_ref": format_session_ref(realm, session_id),
                    "session_created": session_created,
                    "public_error_class": format!("{:?}", authority.public_error_class),
                    "resumable": authority.resumable,
                }),
            }
        }
        meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionWaitFailurePublicErrorClass::SessionNotRunning => {
            let kind = runtime_completion_wait_failure_api_kind(authority.public_reason);
            ApiError::SessionNotRunningWithData {
                message: format!("session {}: {error}", format_session_ref(realm, session_id)),
                details: json!({
                    "kind": kind,
                    "reason": kind,
                    "session_id": session_id.to_string(),
                    "session_ref": format_session_ref(realm, session_id),
                    "session_created": session_created,
                    "input_id": input_id.map(ToString::to_string),
                    "stopped_at": error.requeued_stopped_at(),
                    "resumable": authority.resumable,
                }),
            }
        }
    }
}

/// The `details.kind` of a waiter failure's generated reason.
fn runtime_completion_wait_failure_api_kind(
    public_reason: meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionWaitFailurePublicReason,
) -> &'static str {
    match public_reason {
        meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionWaitFailurePublicReason::CompletionChannelClosed => {
            "completion_channel_closed"
        }
        meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionWaitFailurePublicReason::CompletionAuthorityUnavailable => {
            "completion_authority_unavailable"
        }
        meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionWaitFailurePublicReason::RequeuedAcrossStop => {
            "requeued_across_stop"
        }
    }
}

fn runtime_completion_wait_failure_api_code(
    public_reason: meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionWaitFailurePublicReason,
) -> &'static str {
    match public_reason {
        meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionWaitFailurePublicReason::CompletionChannelClosed => {
            "RUNTIME_COMPLETION_CHANNEL_CLOSED"
        }
        meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionWaitFailurePublicReason::CompletionAuthorityUnavailable => {
            "RUNTIME_COMPLETION_AUTHORITY_UNAVAILABLE"
        }
        meerkat_runtime::meerkat_machine::dsl::RuntimeCompletionWaitFailurePublicReason::RequeuedAcrossStop => {
            "RUNTIME_COMPLETION_REQUEUED_ACROSS_STOP"
        }
    }
}

fn missing_runtime_terminal_evidence_error(
    request_kind: &'static str,
    outcome: &meerkat_runtime::AcceptOutcome,
    session_id: &SessionId,
    realm: &meerkat_core::RealmId,
    session_created: bool,
) -> ApiError {
    ApiError::InternalWithData {
        message: format!(
            "runtime accepted REST {request_kind} input without completion terminal evidence"
        ),
        code: "MISSING_RUNTIME_TERMINAL_EVIDENCE".to_string(),
        details: json!({
            "session_id": session_id.to_string(),
            "session_ref": format_session_ref(realm, session_id),
            "session_created": session_created,
            "resumable": true,
            "accept_outcome": format!("{outcome:?}"),
            "authority": "runtime/session",
        }),
    }
}

async fn completion_handle_to_api_result(
    request_kind: &'static str,
    state: &AppState,
    outcome: &meerkat_runtime::AcceptOutcome,
    handle: Option<meerkat_runtime::completion::CompletionHandle>,
    session_id: &SessionId,
    realm: &meerkat_core::RealmId,
    session_created: bool,
) -> Result<meerkat_core::types::RunResult, ApiError> {
    let Some(handle) = handle else {
        return Err(missing_runtime_terminal_evidence_error(
            request_kind,
            outcome,
            session_id,
            realm,
            session_created,
        ));
    };
    let waited_input_id = match outcome {
        meerkat_runtime::AcceptOutcome::Accepted { input_id, .. } => Some(input_id),
        meerkat_runtime::AcceptOutcome::Deduplicated { existing_id, .. } => Some(existing_id),
        _ => None,
    };
    let completion = match handle.wait().await {
        Ok(completion) => completion,
        Err(error) => {
            return Err(completion_wait_error_to_api_error(
                state,
                error,
                session_id,
                waited_input_id,
                realm,
                session_created,
            )
            .await);
        }
    };
    completion_outcome_to_api_result(completion, session_id, realm, session_created)
}

fn resolve_session_id_for_state(input: &str, state: &AppState) -> Result<SessionId, ApiError> {
    let locator = SessionLocator::parse(input)
        .map_err(|e| ApiError::BadRequest(format!("Invalid session locator '{input}': {e}")))?;
    if let Some(locator_realm) = locator.realm_id.as_ref()
        && locator_realm != &state.realm
    {
        return Err(ApiError::BadRequest(format!(
            "Session locator realm '{}' does not match active realm '{}'",
            locator_realm, state.realm
        )));
    }
    Ok(locator.session_id)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InterruptNoopTarget {
    Present,
    Missing,
}

fn interrupt_noop_target_for_presence(present: bool) -> InterruptNoopTarget {
    if present {
        InterruptNoopTarget::Present
    } else {
        InterruptNoopTarget::Missing
    }
}

async fn interrupt_noop_target(
    state: &AppState,
    session_id: &SessionId,
) -> Result<InterruptNoopTarget, ApiError> {
    // The committed snapshot answers presence and the mob-member marker while
    // the session's durable run holds a provisional tail.
    match state
        .session_service
        .load_committed_session_tolerating_tail(session_id)
        .await
    {
        Ok(Some(session)) => {
            if session_archived_by_authority(state, session_id, &session)
                .await
                .map_err(|err| ApiError::Internal(err.to_string()))?
            {
                return Ok(InterruptNoopTarget::Missing);
            }
            if session_metadata_marks_mob_member(&session) {
                #[cfg(feature = "mob")]
                {
                    let owns_mob_session =
                        state.mob_state.owns_live_bridge_session(session_id).await
                            || state
                                .mob_state
                                .owns_persisted_bridge_session(session_id)
                                .await;
                    return Ok(interrupt_noop_target_for_presence(owns_mob_session));
                }
                #[cfg(not(feature = "mob"))]
                return Ok(InterruptNoopTarget::Missing);
            }
            return Ok(interrupt_noop_target_for_presence(true));
        }
        Ok(_) => {}
        Err(SessionError::NotFound { .. }) => {}
        Err(err) => {
            return Err(ApiError::Internal(format!(
                "Failed to load session before interrupt no-op: {err}"
            )));
        }
    }

    #[cfg(feature = "mob")]
    if state.mob_state.owns_live_bridge_session(session_id).await
        || state
            .mob_state
            .owns_persisted_bridge_session(session_id)
            .await
    {
        match state.mob_state.session_service().read(session_id).await {
            Ok(_) => {
                return Ok(interrupt_noop_target_for_presence(true));
            }
            Err(SessionError::NotFound { .. }) => {}
            Err(err) => {
                return Err(ApiError::Internal(format!(
                    "Failed to inspect mob session before interrupt no-op: {err}"
                )));
            }
        }
    }

    match state.session_service.read(session_id).await {
        Ok(_) => {
            return Ok(interrupt_noop_target_for_presence(true));
        }
        Err(SessionError::NotFound { .. }) => {}
        Err(err) => {
            return Err(ApiError::Internal(format!(
                "Failed to inspect session before interrupt no-op: {err}"
            )));
        }
    }

    Ok(interrupt_noop_target_for_presence(false))
}

fn resolve_schedule_id(input: &str) -> Result<meerkat::ScheduleId, ApiError> {
    meerkat::ScheduleId::parse(input)
        .map_err(|e| ApiError::BadRequest(format!("Invalid schedule id '{input}': {e}")))
}

fn schedule_error_to_api(error: meerkat::ScheduleDomainError) -> ApiError {
    match error {
        meerkat::ScheduleDomainError::Store(meerkat::ScheduleStoreError::ScheduleNotFound {
            schedule_id,
        }) => ApiError::NotFound(format!("Schedule not found: {schedule_id}")),
        // No schedule capability here: the backend lacks it, or the schedule
        // host that judged identity targets has stopped (as the schedule
        // tools report it).
        meerkat::ScheduleDomainError::Store(meerkat::ScheduleStoreError::UnsupportedBackend {
            ..
        })
        | meerkat::ScheduleDomainError::DriverStopped => {
            ApiError::ServiceUnavailable(error.to_string())
        }
        meerkat::ScheduleDomainError::InvalidSchedule(_)
        | meerkat::ScheduleDomainError::InvalidTrigger(_)
        | meerkat::ScheduleDomainError::InvalidCron(_) => ApiError::BadRequest(error.to_string()),
        // A schedule write that another writer overtook at every attempt
        // the service makes: the store's refusal of a concurrent write is a
        // conflict with the schedule's current state, not a server fault.
        // The caller can make the request again.
        meerkat::ScheduleDomainError::Store(meerkat::ScheduleStoreError::Concurrency(_)) => {
            ApiError::Conflict(error.to_string())
        }
        other => ApiError::Internal(other.to_string()),
    }
}

fn schedule_tool_error_to_api(error: meerkat::ScheduleToolError) -> ApiError {
    match error.code {
        meerkat::SCHEDULE_TOOL_INVALID_ARGUMENTS => ApiError::BadRequest(error.message),
        meerkat::SCHEDULE_TOOL_NOT_FOUND => ApiError::NotFound(error.message),
        meerkat::SCHEDULE_TOOL_CAPABILITY_UNAVAILABLE => {
            ApiError::ServiceUnavailable(error.message)
        }
        _ => ApiError::Internal(error.message),
    }
}

fn workgraph_error_to_api(error: meerkat::WorkGraphError) -> ApiError {
    let message = error.to_string();
    match meerkat::WorkGraphMachine::public_error_class(&error) {
        Ok(public_class) => workgraph_public_error_class_to_api(public_class, message),
        Err(classification_error) => ApiError::Internal(format!(
            "generated WorkGraph error classification failed: {classification_error}; original error: {message}"
        )),
    }
}

fn workgraph_public_error_class_to_api(
    public_class: meerkat::WorkGraphPublicErrorClass,
    message: String,
) -> ApiError {
    match public_class {
        meerkat::WorkGraphPublicErrorClass::NotFound => ApiError::NotFound(message),
        meerkat::WorkGraphPublicErrorClass::Conflict
        | meerkat::WorkGraphPublicErrorClass::InvalidTransition
        | meerkat::WorkGraphPublicErrorClass::InvalidArguments => ApiError::BadRequest(message),
        meerkat::WorkGraphPublicErrorClass::CapabilityUnavailable => {
            ApiError::ServiceUnavailable(message)
        }
        meerkat::WorkGraphPublicErrorClass::StoreError => ApiError::Internal(message),
    }
}

#[derive(Debug, Deserialize, Default)]
struct WorkGraphItemsQuery {
    #[serde(default)]
    realm_id: Option<String>,
    #[serde(default)]
    namespace: Option<meerkat::WorkNamespace>,
    #[serde(default)]
    all_namespaces: bool,
    #[serde(default)]
    statuses: Vec<meerkat::WorkStatus>,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    include_terminal: bool,
    #[serde(default)]
    limit: Option<usize>,
    /// The `next_cursor` of the previous page.
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct WorkGraphReadyQuery {
    #[serde(default)]
    realm_id: Option<String>,
    #[serde(default)]
    namespace: Option<meerkat::WorkNamespace>,
    #[serde(default)]
    labels: Vec<String>,
    #[serde(default)]
    limit: Option<usize>,
    /// The `next_cursor` of the previous page (`GET /workgraph/ready`).
    #[serde(default)]
    cursor: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct WorkGraphEventsQuery {
    #[serde(default)]
    realm_id: Option<String>,
    #[serde(default)]
    namespace: Option<meerkat::WorkNamespace>,
    #[serde(default)]
    all_namespaces: bool,
    #[serde(default)]
    after_seq: Option<i64>,
    #[serde(default)]
    limit: Option<usize>,
}

impl From<WorkGraphItemsQuery> for meerkat::WorkItemFilter {
    fn from(value: WorkGraphItemsQuery) -> Self {
        Self {
            realm_id: value.realm_id,
            namespace: value.namespace,
            all_namespaces: value.all_namespaces,
            statuses: value.statuses,
            labels: value.labels,
            include_terminal: value.include_terminal,
            limit: value.limit,
            cursor: value.cursor,
        }
    }
}

impl From<WorkGraphItemsQuery> for meerkat::WorkGraphSnapshotFilter {
    fn from(value: WorkGraphItemsQuery) -> Self {
        Self {
            realm_id: value.realm_id,
            namespace: value.namespace,
            all_namespaces: value.all_namespaces,
            statuses: value.statuses,
            labels: value.labels,
            include_terminal: value.include_terminal,
            limit: value.limit,
            cursor: value.cursor,
        }
    }
}

impl From<WorkGraphReadyQuery> for meerkat::ReadyWorkFilter {
    fn from(value: WorkGraphReadyQuery) -> Self {
        Self {
            realm_id: value.realm_id,
            namespace: value.namespace,
            labels: value.labels,
            limit: value.limit,
            cursor: value.cursor,
        }
    }
}

impl From<WorkGraphEventsQuery> for meerkat::WorkGraphEventFilter {
    fn from(value: WorkGraphEventsQuery) -> Self {
        Self {
            realm_id: value.realm_id,
            namespace: value.namespace,
            all_namespaces: value.all_namespaces,
            after_seq: value.after_seq,
            limit: value.limit,
        }
    }
}

/// Extract an optional `RequestContext` from the `X-Meerkat-Request-Id` header
/// and register it with the canonical surface request executor.
///
/// Requests without the header are not tracked (returns `Ok(None)`). Empty or
/// malformed headers surface as `BadRequest`. Duplicate keys are rejected via
/// the executor's typed admission outcome.
fn extract_request_context(
    headers: &axum::http::HeaderMap,
    executor: &SurfaceRequestExecutor,
) -> Result<Option<RequestContext>, ApiError> {
    let Some(header_value) = headers.get("x-meerkat-request-id") else {
        return Ok(None);
    };
    let request_id = header_value
        .to_str()
        .map_err(|_| ApiError::BadRequest("X-Meerkat-Request-Id must be valid UTF-8".into()))?
        .trim();
    if request_id.is_empty() {
        return Err(ApiError::BadRequest(
            "X-Meerkat-Request-Id must not be empty".into(),
        ));
    }
    match executor.try_begin_request(request_id, noop_request_action()) {
        Ok(ctx) => Ok(Some(ctx)),
        Err(RequestAdmissionError::AlreadyExists) => Err(ApiError::DuplicateRequestId {
            request_id: request_id.to_string(),
        }),
        Err(RequestAdmissionError::AuthorityRejected { .. }) => Err(ApiError::Internal(format!(
            "generated request authority rejected admission for request: {request_id}"
        ))),
    }
}

/// Install cancellation for the exact input accepted for this request.
///
/// Before admission, cancellation remains request-local. `RequestContext`
/// linearizes this action with the cancel transition, so cancellation that
/// won during admission immediately targets the accepted input rather than a
/// replacement session run.
async fn install_exact_rest_input_cancel(
    context: &RequestContext,
    adapter: Arc<meerkat_runtime::MeerkatMachine>,
    session_id: SessionId,
    input_id: meerkat_core::lifecycle::InputId,
) -> meerkat::surface::CancelActionInstallOutcome {
    context
        .install_cancel_action_or_cancelled(request_action(move || {
            let adapter = Arc::clone(&adapter);
            let session_id = session_id.clone();
            let input_id = input_id.clone();
            async move {
                if let Err(error) = adapter
                    .cancel_input_if_present(&session_id, &input_id, "REST request cancelled")
                    .await
                {
                    tracing::warn!(
                        %session_id,
                        %input_id,
                        %error,
                        "exact REST request input cancellation did not settle"
                    );
                }
            }
        }))
        .await
}

/// Drive a `RequestTerminal` outcome through the canonical surface request
/// executor: `Publish(val)` must claim committed publication before the
/// response is returned; if cancel arrived first, the cancellation response
/// wins. `RespondWithoutPublish(val)` routes through `finish_unpublished` so
/// any late cancel that arrived first still supersedes the response.
async fn with_request_lifecycle(
    executor: &SurfaceRequestExecutor,
    ctx: Option<RequestContext>,
    outcome: RequestTerminal<Result<Json<SessionResponse>, ApiError>>,
) -> Result<Json<SessionResponse>, ApiError> {
    let request_key = ctx.as_ref().map(|ctx| ctx.key().to_string());
    match executor
        .resolve_terminal(request_key.as_deref(), outcome)
        .await
    {
        RequestTerminalResolution::Emit(val) => val,
        RequestTerminalResolution::Cancelled => Err(ApiError::RequestCancelled { details: None }),
        RequestTerminalResolution::LifecycleError(err) => Err(ApiError::Internal(format!(
            "request lifecycle rejected publish response: {err}"
        ))),
    }
}

/// Create and run a new session. Extracts the optional request-lifecycle
/// context from `X-Meerkat-Request-Id`, runs the typed inner body, and routes
/// the `RequestTerminal` outcome through the canonical surface request
/// executor seam.
async fn create_session(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(req): Json<CreateSessionRequest>,
) -> Result<Json<SessionResponse>, ApiError> {
    let req_ctx = extract_request_context(&headers, &state.request_executor)?;
    let executor = state.request_executor.clone();
    let outcome = Box::pin(create_session_inner(&state, req, req_ctx.clone(), None)).await;
    with_request_lifecycle(&executor, req_ctx, outcome).await
}

async fn help(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(req): Json<meerkat_contracts::HelpRequest>,
) -> Result<Json<SessionResponse>, ApiError> {
    // Like every help entry point, POST /help builds its session from the one
    // shared help session: the embedded skills whole in the system prompt and
    // the read-only reference tools as the session's only tools.
    let help = meerkat::help::help_session();
    let create_req = help_request_to_create_session(req, help.system_prompt)?;
    let req_ctx = extract_request_context(&headers, &state.request_executor)?;
    let executor = state.request_executor.clone();
    let outcome = Box::pin(create_session_inner(
        &state,
        create_req,
        req_ctx.clone(),
        Some((help.tools, help.tool_access_policy)),
    ))
    .await;
    with_request_lifecycle(&executor, req_ctx, outcome).await
}

/// The create request of a help session: the help system prompt, no
/// preloaded skills, and every tool category off.
fn help_request_to_create_session(
    req: meerkat_contracts::HelpRequest,
    system_prompt: String,
) -> Result<CreateSessionRequest, ApiError> {
    let prompt = meerkat::help::render_help_prompt(&req)
        .map_err(|err| ApiError::BadRequest(err.to_string()))?;
    let provider = req
        .provider
        .as_deref()
        .map(|raw| {
            Provider::parse_strict(raw)
                .ok_or_else(|| ApiError::BadRequest(format!("invalid help provider `{raw}`")))
        })
        .transpose()?;

    Ok(CreateSessionRequest {
        prompt: prompt.into(),
        injected_context: None,
        transient_turn_context: None,
        system_prompt: meerkat::SystemPromptOverride::Set(system_prompt),
        model: req.model,
        provider,
        max_tokens: req.max_tokens,
        auth_binding: None,
        output_schema: None,
        structured_output_retries: None,
        verbose: false,
        keep_alive: Some(false),
        comms_name: None,
        peer_meta: None,
        hooks_override: None,
        enable_builtins: Some(false),
        enable_shell: Some(false),
        enable_memory: Some(false),
        enable_mob: Some(false),
        enable_schedule: Some(false),
        enable_web_search: Some(false),
        enable_workgraph: Some(false),
        budget_limits: None,
        provider_params: None,
        reasoning_effort: None,
        preload_skills: None,
        skill_refs: None,
        labels: None,
        additional_instructions: None,
        app_context: None,
        shell_env: None,
    })
}

fn create_session_error_to_api(err: SessionError) -> ApiError {
    if let Some(unavailable) = session_runtime_unavailable_api_error(&err) {
        return unavailable;
    }
    if let Some(busy) = session_busy_api_error(&err) {
        return busy;
    }
    if let Some(held) = session_durable_hold_api_error(&err) {
        return held;
    }
    if let Some(refused) = reasoning_effort_refused_api_error(&err) {
        return refused;
    }
    if let Some(refused) = account_model_refused_api_error(&err) {
        return refused;
    }
    let message = err.to_string();
    // A build that provider authentication prevented keeps the answer it
    // had (HTTP 500 `AGENT_ERROR` and the error's text) and carries the
    // typed failure as details.
    if let Some(auth) = provider_auth_api_error(&err, "AGENT_ERROR", message.clone()) {
        return auth;
    }
    match err.primary_error() {
        SessionError::NotFound { .. } => ApiError::NotFound(message),
        SessionError::Busy { .. } => ApiError::BadRequest(message),
        SessionError::Agent(error) => match error.primary_error() {
            meerkat_core::error::AgentError::Cancelled => {
                ApiError::RequestCancelled { details: None }
            }
            meerkat_core::error::AgentError::ConfigError(_) => ApiError::BadRequest(message),
            _ => ApiError::Agent(message),
        },
        _ => ApiError::Agent(message),
    }
}

/// Create and run a new session (typed-terminal inner body).
/// `help_tools` are a help session's only tools, with the launch tool access
/// policy that admits only them: the tools replace the per-session live MCP
/// adapter every other session gets, and the session persists the policy, so
/// a later resume keeps it.
async fn create_session_inner(
    state: &AppState,
    req: CreateSessionRequest,
    req_ctx: Option<RequestContext>,
    help_tools: Option<(
        Arc<dyn meerkat_core::AgentToolDispatcher>,
        meerkat_core::ops::ToolAccessPolicy,
    )>,
) -> RequestTerminal<Result<Json<SessionResponse>, ApiError>> {
    // --- Validation (pre-stateful work) ---
    if let Err(e) = validate_public_peer_meta(req.peer_meta.as_ref()) {
        return RequestTerminal::RespondWithoutPublish(Err(e));
    }
    if let Err(e) = validate_public_surface_metadata(req.labels.as_ref(), req.app_context.as_ref())
    {
        return RequestTerminal::RespondWithoutPublish(Err(e));
    }
    // The level has one home, the build's provider params: both spellings
    // of it must agree before anything is built.
    let build_provider_params = match create_session_build_provider_params(&req) {
        Ok(params) => params,
        Err(e) => return RequestTerminal::RespondWithoutPublish(Err(e)),
    };
    let keep_alive_override = match resolve_keep_alive(req.keep_alive) {
        Ok(v) => v,
        Err(e) => return RequestTerminal::RespondWithoutPublish(Err(e)),
    };
    // Create: no persisted session to inherit from, so None → false.
    let keep_alive = keep_alive_override.unwrap_or(false);
    let resume_override_mask = create_session_resume_override_mask(&req, keep_alive_override);
    let model_resolution = match resolve_rest_create_session_model_for_state(
        state,
        req.model.clone(),
        req.provider,
        req.auth_binding.clone().map(Into::into),
    )
    .await
    {
        Ok(resolution) => resolution,
        Err(err) => return RequestTerminal::RespondWithoutPublish(Err(err)),
    };
    let model = model_resolution.model.clone();
    let max_tokens = req.max_tokens.unwrap_or(state.max_tokens);
    let skill_references = match canonical_skill_keys_for_state(state, req.skill_refs.clone()).await
    {
        Ok(v) => v,
        Err(e) => return RequestTerminal::RespondWithoutPublish(Err(e)),
    };

    // Early cancel check — before any stateful work.
    if let Some(ctx) = req_ctx.as_ref()
        && ctx.cancel_already_requested()
    {
        return RequestTerminal::RespondWithoutPublish(Err(ApiError::RequestCancelled {
            details: None,
        }));
    }

    // --- Preclaim: session, runtime registration, MCP adapter ---

    // Pre-create a session to claim the session_id (needed for CallbackPending handling
    // and event forwarding before the service call returns).
    let pre_session = Session::new();
    let session_id = pre_session.id().clone();
    let create_admission = match state
        .session_service
        .reserve_create_session_admission()
        .await
    {
        Ok(admission) => admission,
        Err(err) => {
            return RequestTerminal::RespondWithoutPublish(Err(ApiError::Conflict(
                err.to_string(),
            )));
        }
    };
    let bindings = match state
        .runtime_adapter
        .prepare_bindings(session_id.clone())
        .await
    {
        Ok(v) => v,
        Err(e) => {
            let message = format!("failed to prepare runtime bindings: {e}");
            return RequestTerminal::RespondWithoutPublish(Err(ApiError::Internal(message)));
        }
    };

    // Set up event forwarding: caller channel -> broadcast
    let (caller_event_tx, caller_event_rx) = mpsc::channel::<EventEnvelope<AgentEvent>>(100);
    let forward_task = spawn_event_forwarder(
        caller_event_rx,
        state.event_tx.clone(),
        session_id.clone(),
        req.verbose,
    );

    // Create MCP adapter and compose with external tools. A help session's
    // only tools are its help tools, so it gets no live MCP adapter.
    #[cfg(feature = "mcp")]
    let mcp_external_tools = if help_tools.is_some() {
        None
    } else {
        let adapter = Arc::new(McpRouterAdapter::new(session_mcp_router(
            state,
            &session_id,
        )));
        let adapter_dispatcher: Arc<dyn AgentToolDispatcher> = adapter.clone();
        let (lifecycle_tx, lifecycle_rx) = mpsc::unbounded_channel();
        let mcp_state = SessionMcpState {
            adapter,
            turn_counter: 0,
            lifecycle_tx,
            lifecycle_rx,
            drain_task_running: Arc::new(AtomicBool::new(false)),
        };
        state
            .mcp_sessions
            .write()
            .await
            .insert(session_id.clone(), mcp_state);
        Some(adapter_dispatcher)
    };
    #[cfg(not(feature = "mcp"))]
    let mcp_external_tools: Option<Arc<dyn meerkat_core::AgentToolDispatcher>> = None;

    if let Some(ctx) = req_ctx.as_ref() {
        // The session is not durable yet, so a cancelled preclaim may release
        // only its provisional runtime/MCP resources. No run is owned until an
        // exact accepted InputId is available below.
        if ctx.cancel_already_requested() {
            let error = cleanup_rest_session_after_api_error(
                state,
                &session_id,
                ApiError::RequestCancelled { details: None },
                "clean up cancelled REST session preclaim",
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
    }

    let current_generation = state.config_runtime.get().await.ok().map(|s| s.generation);
    let initial_identity =
        match resolve_validation_identity_for_state(state, &model, Some(model_resolution.provider))
            .await
        {
            Ok(identity) => identity,
            Err(err) => {
                let error = cleanup_rest_session_after_api_error(
                    state,
                    &session_id,
                    ApiError::BadRequest(err),
                    "clean up REST runtime after validation error",
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
        };
    let help_run = help_tools.is_some();
    let (help_tools, help_tool_access_policy) = help_tools.unzip();
    let mut build = SessionBuildOptions {
        model_fallback: None,
        tool_access_policy: help_tool_access_policy,
        declared_tool_restriction: None,
        tool_dispatch_admission: None,
        application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
        tool_consequence_policy_registry: None,
        custom_models: std::collections::BTreeMap::new(),
        image_generation_provider: None,
        auto_compact_threshold_override: None,
        compaction_curator_override: None,
        provider: Some(model_resolution.provider),
        override_comms: Default::default(),
        self_hosted_server_id: initial_identity.self_hosted_server_id.clone(),
        output_schema: req.output_schema,
        structured_output_retries: req.structured_output_retries,
        hooks_override: req.hooks_override.unwrap_or_default(),
        comms_name: req.comms_name.clone(),
        peer_meta: req.peer_meta.clone(),
        resume_session: Some(pre_session),
        // `pre_session` only claims the new session's id.
        resume_session_intent: meerkat_core::SessionBuildIntent::Mint,
        budget_limits: req.budget_limits,
        provider_params: build_provider_params,
        external_tools: help_tools.or(mcp_external_tools),
        // The session service decides hosting when it creates the actor.
        hosting: meerkat_core::session_hosting::SessionHostingIntent::default(),
        mcp_servers: Vec::new(),
        refused_mcp_servers: Vec::new(),
        recoverable_tool_defs: None,
        llm_client_override: state
            .llm_client_override
            .clone()
            .map(encode_llm_client_override_for_service),
        mcp_auth_resolver_override: None,
        session_comms_runtime_override: None,
        prepared_controller: None,
        host_prompt_sections: Default::default(),
        agent_llm_client_decorator: None,
        override_builtins: ToolCategoryOverride::from_override(req.enable_builtins),
        override_shell: ToolCategoryOverride::from_override(req.enable_shell),
        override_schedule: ToolCategoryOverride::from_override(req.enable_schedule),
        override_workgraph: ToolCategoryOverride::from_override(req.enable_workgraph),
        override_memory: ToolCategoryOverride::from_override(req.enable_memory),
        override_mob: ToolCategoryOverride::Inherit,
        override_image_generation: ToolCategoryOverride::Inherit,
        override_web_search: ToolCategoryOverride::from_override(req.enable_web_search),
        schedule_tools: None,
        workgraph_tools: None,
        workgraph_namespace_grant: None,
        host_tools: None,
        mob_tool_authority_context: None,
        preload_skills: req.preload_skills.clone(),
        realm_id: Some(state.realm.clone()),
        instance_id: state.instance_id.clone(),
        backend: meerkat_core::RecoveryBackendKind::parse(&state.backend),
        config_generation: current_generation,
        auth_binding: model_resolution.auth_binding,
        // REST is not a mob runtime. On resume the factory preserves the
        // persisted mob_member_binding from the resumed session metadata.
        mob_member_binding: None,
        mob_incarnation: None,
        keep_alive,
        checkpointer: None,
        silent_comms_intents: Vec::new(),
        max_inline_peer_notifications: None,
        app_context: req.app_context,
        fork_source: None,
        prompt_context_fork_source: None,
        additional_instructions: req.additional_instructions,
        // The help marker makes every rebuild of a help session from storage
        // refuse it.
        initial_metadata_entries: help_run
            .then(meerkat::help::help_session_metadata_entry)
            .into_iter()
            .collect(),
        initial_tool_filter: None,
        initial_tool_visibility_state: None,
        shell_env: req.shell_env,
        shell_timeout_secs: None,
        resume_override_mask,
        call_timeout_override: Default::default(),
        blob_store_override: None,
        mob_tools: None,
        runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
        initial_turn_metadata: None,
        initial_work_authorization: None,
        grant_gated_tools: None,
        grant_gated_tools_where_mounted: None,
    };
    build.apply_generated_create_only_mob_operator_access(ToolCategoryOverride::from_override(
        req.enable_mob,
    ));
    let create_provider = build.provider;

    let svc_req = SvcCreateSessionRequest {
        injected_context: Vec::new(),
        model: model.to_string(),
        prompt: req.prompt.clone(),
        system_prompt: req.system_prompt,
        max_tokens: Some(max_tokens),
        event_tx: Some(caller_event_tx.clone()),
        initial_turn: InitialTurnPolicy::Defer,
        deferred_prompt_policy: DeferredPromptPolicy::Discard,
        build: Some(build),
        labels: req.labels,
    };

    let validation_identity =
        match resolve_validation_identity_for_state(state, &svc_req.model, create_provider).await {
            Ok(identity) => identity,
            Err(err) => {
                let error = cleanup_rest_session_after_api_error(
                    state,
                    &session_id,
                    ApiError::BadRequest(err),
                    "clean up REST runtime after validation error",
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
        };
    if let Err(err) =
        validate_prompt_video_input_for_state(state, &svc_req.prompt, &validation_identity).await
    {
        let error = cleanup_rest_session_after_api_error(
            state,
            &session_id,
            prompt_video_input_error_to_api(err),
            "clean up REST runtime after prompt validation error",
        )
        .await;
        drop(caller_event_tx);
        drain_event_forwarder(&session_id, forward_task).await;
        return RequestTerminal::RespondWithoutPublish(Err(error));
    }

    let adapter = state.runtime_adapter.clone();

    // Create session with Defer, then route through runtime
    let actor_witness_slot = meerkat::LiveSessionActorWitnessSlot::default();
    let create_result = match state
        .session_service
        .create_session_with_reserved_admission_and_actor_witness(
            svc_req,
            create_admission,
            &actor_witness_slot,
        )
        .await
    {
        Ok(result) => result,
        Err(err) => {
            let error = cleanup_rest_session_after_api_error(
                state,
                &session_id,
                create_session_error_to_api(err),
                "clean up REST runtime after session creation error",
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
    };

    if let Err(error) = ensure_rest_session_runtime_executor_for_actor_slot(
        state,
        &create_result.session_id,
        actor_witness_slot,
    )
    .await
    {
        let error = cleanup_rest_session_after_api_error(
            state,
            &session_id,
            runtime_executor_attach_error_to_api(error),
            "clean up REST runtime after executor attach failure",
        )
        .await;
        drop(caller_event_tx);
        drain_event_forwarder(&session_id, forward_task).await;
        return RequestTerminal::RespondWithoutPublish(Err(error));
    }

    // Update peer-ingress context so live sessions always get attached ingress
    // and idle keep_alive sessions retain a persistent host drain.
    #[cfg(feature = "comms")]
    {
        let comms_rt = state.session_service.comms_runtime(&session_id).await;
        if let Err(error) = adapter
            .update_peer_ingress_context(&session_id, keep_alive, comms_rt)
            .await
        {
            let error = cleanup_rest_session_after_api_error(
                state,
                &session_id,
                ApiError::Internal(format!("failed to update peer ingress context: {error}")),
                "clean up REST runtime after peer-ingress update failure",
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
    }

    // Create input and route through runtime. Injected context lowers
    // through the prompt input's typed slot so the runtime batch places the
    // InjectedContext-role appends immediately before the user append.
    let input = meerkat_runtime::Input::Prompt(
        meerkat_runtime::PromptInput::from_content_input(
            req.prompt,
            Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    keep_alive: resolve_turn_keep_alive_policy(keep_alive_override),
                    skill_references,
                    turn_tool_overlay: None,
                    additional_instructions: None,
                    transient_turn_context: req.transient_turn_context.clone(),
                    ..Default::default()
                },
            ),
        )
        .with_injected_context(req.injected_context.unwrap_or_default()),
    );

    // Final cancel recheck before submitting input. The exact cancellation
    // action cannot be installed until acceptance returns its InputId.
    if let Some(ctx) = req_ctx.as_ref()
        && ctx.cancel_already_requested()
    {
        drop(caller_event_tx);
        drain_event_forwarder(&session_id, forward_task).await;
        return RequestTerminal::RespondWithoutPublish(Err(ApiError::RequestCancelled {
            details: None,
        }));
    }

    let (outcome, handle) = match adapter
        .accept_input_with_completion(&create_result.session_id, input)
        .await
    {
        Ok(pair) => pair,
        Err(err) => {
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::Publish(Err(ApiError::InternalWithData {
                message: err.to_string(),
                code: "SESSION_CREATED_WITH_TURN_FAILURE".to_string(),
                details: json!({
                    "session_id": session_id.to_string(),
                    "session_ref": format_session_ref(&state.realm, &session_id),
                    "session_created": true,
                    "resumable": true,
                }),
            }));
        }
    };

    if let meerkat_runtime::AcceptOutcome::Accepted { input_id, .. } = &outcome
        && let Some(ctx) = req_ctx.as_ref()
    {
        let _ = install_exact_rest_input_cancel(
            ctx,
            Arc::clone(&adapter),
            session_id.clone(),
            input_id.clone(),
        )
        .await;
    }

    let handle = handle.map(|handle| {
        wrap_rest_runtime_completion_cleanup(state.clone(), session_id.clone(), handle)
    });
    let result = completion_handle_to_api_result(
        "create",
        state,
        &outcome,
        handle,
        &session_id,
        &state.realm,
        true,
    )
    .await;

    // Drop the sender so the forwarder sees channel closure and can drain.
    drop(caller_event_tx);
    drain_event_forwarder(&session_id, forward_task).await;

    match result {
        Ok(run_result) => {
            RequestTerminal::Publish(Ok(Json(run_result_to_response(run_result, &state.realm))))
        }
        Err(err) => {
            // SESSION_CREATED_WITH_TURN_FAILURE: session exists and is preserved
            // for resumption. Do NOT tear down MCP or comms sidecars — they belong
            // to the live session.
            let message = match err {
                ApiError::Internal(msg) => msg,
                other => return RequestTerminal::Publish(Err(other)),
            };
            RequestTerminal::Publish(Err(session_created_with_turn_failure_api_error(
                message,
                &session_id,
                &state.realm,
                None,
                None,
            )))
        }
    }
}

/// Parse repeatable `label` query params into a `BTreeMap`.
///
/// Each param is expected as `key=value`. Returns an error for params without `=`.
fn parse_label_filters(
    raw: Option<Vec<String>>,
) -> Result<Option<BTreeMap<String, String>>, String> {
    let labels = match raw {
        Some(l) if !l.is_empty() => l,
        _ => return Ok(None),
    };
    let mut map = BTreeMap::new();
    for s in labels {
        let (k, v) = s
            .split_once('=')
            .ok_or_else(|| format!("malformed label filter, expected key=value: {s}"))?;
        map.insert(k.to_string(), v.to_string());
    }
    Ok(if map.is_empty() { None } else { Some(map) })
}

/// The JSON body of `POST /schedules` and `PATCH /schedules/{id}`.
///
/// It is the plain JSON body in every respect but one. A body that does not
/// read because it writes `reasoning_effort` directly in a `create` spec or
/// on a prompt action is a refused schedule, not a malformed body: it gets
/// the answer the schedule service gives the `provider_params` form (400
/// with the refusal's sentence), so the refusal has one answer on this door.
/// The schedule types refuse the member when they are read, and a parser
/// reports that as text only, so the refusal is recognised by its sentence
/// (`meerkat_schedule::direct_reasoning_effort_refusal`, reached through the
/// facade). Every other rejection is
/// the JSON extractor's own, unchanged.
struct ScheduleRequestJson<T>(T);

impl<S, T> axum::extract::FromRequest<S> for ScheduleRequestJson<T>
where
    S: Send + Sync,
    T: serde::de::DeserializeOwned,
{
    type Rejection = Response;

    async fn from_request(
        request: axum::extract::Request,
        state: &S,
    ) -> Result<Self, Self::Rejection> {
        match Json::<T>::from_request(request, state).await {
            Ok(Json(request)) => Ok(Self(request)),
            Err(rejection) => Err(schedule_request_rejection(rejection)),
        }
    }
}

fn schedule_request_rejection(rejection: axum::extract::rejection::JsonRejection) -> Response {
    if let axum::extract::rejection::JsonRejection::JsonDataError(_) = &rejection
        && let Some(refusal) = meerkat::direct_reasoning_effort_refusal(&rejection.body_text())
    {
        return schedule_error_to_api(meerkat::ScheduleDomainError::InvalidSchedule(
            refusal.to_string(),
        ))
        .into_response();
    }
    rejection.into_response()
}

/// Refuse a target on a host runnable the host reserved for itself (the
/// wait runnable of a host that serves WorkGraph waits). The typed routes
/// are a caller's doors, as the schedule tools are: the service's own
/// create and update are the host's writes and ask nothing.
fn refuse_reserved_host_runnable(
    state: &AppState,
    target: &meerkat::TargetBinding,
) -> Result<(), ApiError> {
    state
        .schedule_service
        .refuse_reserved_host_runnable(target)
        .map_err(|refusal| ApiError::BadRequest(refusal.to_string()))
}

async fn create_schedule(
    State(state): State<AppState>,
    // The released create request, with the definition members it does not
    // hold beside it: a caller that sends the request alone is read as before.
    ScheduleRequestJson(params): ScheduleRequestJson<meerkat_contracts::wire::ScheduleCreateParams>,
) -> Result<Json<meerkat_contracts::wire::ScheduleAnswer>, ApiError> {
    state
        .ensure_schedule_host_started()
        .await
        .map_err(schedule_error_to_api)?;
    refuse_reserved_host_runnable(&state, &params.request.target)?;
    let options = params.definition_options();
    state
        .schedule_service
        .create_with_options(params.request, &options)
        .await
        .map(|schedule| meerkat_contracts::wire::ScheduleAnswer::written(&schedule))
        .map(Json)
        .map_err(schedule_error_to_api)
}

async fn schedule_tools() -> Json<Value> {
    Json(json!({ "tools": schedule_tools_list() }))
}

async fn schedule_call(
    State(state): State<AppState>,
    // The canonical wire contract for a schedule tool call is
    // `meerkat_contracts::ScheduleToolCallParams` (shared with the RPC
    // `schedule/call` method and the generated SDK schemas). REST
    // deserializes that contract type directly instead of owning a private
    // handler-local mirror that could drift.
    Json(req): Json<meerkat_contracts::wire::ScheduleToolCallParams>,
) -> Result<Json<Value>, ApiError> {
    state
        .ensure_schedule_host_started()
        .await
        .map_err(schedule_error_to_api)?;
    handle_schedule_tools_call(&state.schedule_service, &req.name, &req.arguments)
        .await
        .map(Json)
        .map_err(schedule_tool_error_to_api)
}

async fn workgraph_list_items(
    State(state): State<AppState>,
    Query(query): Query<WorkGraphItemsQuery>,
) -> Result<Json<meerkat::WorkGraphItemViewsResponse>, ApiError> {
    state
        .workgraph_service
        .list_page_views(query.into())
        .await
        .map(Json)
        .map_err(workgraph_error_to_api)
}

async fn workgraph_get_item(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<WorkGraphReadyQuery>,
) -> Result<Json<meerkat::WorkItemView>, ApiError> {
    let id = meerkat::WorkItemId::new(id).map_err(workgraph_error_to_api)?;
    state
        .workgraph_service
        .get_view(query.realm_id, query.namespace, id)
        .await
        .map(Json)
        .map_err(workgraph_error_to_api)
}

async fn workgraph_ready(
    State(state): State<AppState>,
    Query(query): Query<WorkGraphReadyQuery>,
) -> Result<Json<meerkat::WorkGraphItemViewsResponse>, ApiError> {
    state
        .workgraph_service
        .ready_page_views(query.into())
        .await
        .map(Json)
        .map_err(workgraph_error_to_api)
}

async fn workgraph_snapshot(
    State(state): State<AppState>,
    Query(query): Query<WorkGraphItemsQuery>,
) -> Result<Json<meerkat::WorkGraphSnapshotView>, ApiError> {
    state
        .workgraph_service
        .snapshot_views(query.into())
        .await
        .map(Json)
        .map_err(workgraph_error_to_api)
}

/// The event page answer with what the store recorded beside each event (who
/// wrote it, the labels before it). The route takes no feed filter.
async fn workgraph_events(
    State(state): State<AppState>,
    Query(query): Query<WorkGraphEventsQuery>,
) -> Result<Json<meerkat::WorkGraphFeedPage>, ApiError> {
    state
        .workgraph_service
        .events_page_in_feed(query.into(), &meerkat::WorkGraphFeedFilter::default())
        .await
        .map(Json)
        .map_err(workgraph_error_to_api)
}

async fn workgraph_goal_status(
    State(state): State<AppState>,
    Json(request): Json<meerkat::GoalStatusRequest>,
) -> Result<Json<meerkat::GoalAttentionStatus>, ApiError> {
    state
        .workgraph_service
        .goal_attention_status(request)
        .await
        .map(Json)
        .map_err(workgraph_error_to_api)
}

async fn workgraph_attention_list(
    State(state): State<AppState>,
    Json(request): Json<meerkat::AttentionListRequest>,
) -> Result<Json<meerkat::AttentionListResult>, ApiError> {
    state
        .workgraph_service
        .list_attention(request)
        .await
        .map(Json)
        .map_err(workgraph_error_to_api)
}

async fn list_schedules(
    State(state): State<AppState>,
) -> Result<Json<meerkat_contracts::wire::ScheduleListAnswer>, ApiError> {
    state
        .schedule_service
        .list()
        .await
        .map(|mut schedules| {
            // The host's own schedules are never a caller's to list.
            schedules.retain(|schedule| !state.schedule_service.is_host_owned(schedule));
            meerkat_contracts::wire::ScheduleListAnswer::from_domain(&schedules)
        })
        .map(Json)
        .map_err(schedule_error_to_api)
}

async fn get_schedule(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<meerkat_contracts::wire::ScheduleAnswer>, ApiError> {
    let schedule_id = resolve_schedule_id(&id)?;
    // A caller's door: the host's own schedule reads as an id that names
    // nothing.
    state
        .schedule_service
        .get_at_callers_door(&schedule_id)
        .await
        .map(|schedule| meerkat_contracts::wire::ScheduleAnswer::read(&schedule))
        .map(Json)
        .map_err(schedule_error_to_api)
}

async fn update_schedule(
    State(state): State<AppState>,
    Path(id): Path<String>,
    ScheduleRequestJson(body): ScheduleRequestJson<meerkat_contracts::wire::ScheduleUpdateBody>,
) -> Result<Json<meerkat_contracts::wire::ScheduleAnswer>, ApiError> {
    let schedule_id = resolve_schedule_id(&id)?;
    state
        .ensure_schedule_host_started()
        .await
        .map_err(schedule_error_to_api)?;
    if let Some(target) = &body.request.target {
        refuse_reserved_host_runnable(&state, target)?;
    }
    let options = body.definition_options();
    state
        .schedule_service
        .update_with_options_at_callers_door(&schedule_id, body.request, &options)
        .await
        .map(|schedule| meerkat_contracts::wire::ScheduleAnswer::written(&schedule))
        .map(Json)
        .map_err(schedule_error_to_api)
}

async fn pause_schedule(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<meerkat_contracts::wire::ScheduleAnswer>, ApiError> {
    let schedule_id = resolve_schedule_id(&id)?;
    state
        .ensure_schedule_host_started()
        .await
        .map_err(schedule_error_to_api)?;
    // A caller's door: the host's own schedule is refused as an id that
    // names nothing, before anything is written.
    state
        .schedule_service
        .get_at_callers_door(&schedule_id)
        .await
        .map_err(schedule_error_to_api)?;
    state
        .schedule_service
        .pause(&schedule_id)
        .await
        .map(|schedule| meerkat_contracts::wire::ScheduleAnswer::written(&schedule))
        .map(Json)
        .map_err(schedule_error_to_api)
}

async fn resume_schedule(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<meerkat_contracts::wire::ScheduleAnswer>, ApiError> {
    let schedule_id = resolve_schedule_id(&id)?;
    state
        .ensure_schedule_host_started()
        .await
        .map_err(schedule_error_to_api)?;
    // A caller's door: the host's own schedule is refused as an id that
    // names nothing, before anything is written.
    state
        .schedule_service
        .get_at_callers_door(&schedule_id)
        .await
        .map_err(schedule_error_to_api)?;
    state
        .schedule_service
        .resume(&schedule_id)
        .await
        .map(|schedule| meerkat_contracts::wire::ScheduleAnswer::written(&schedule))
        .map(Json)
        .map_err(schedule_error_to_api)
}

async fn delete_schedule(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<meerkat_contracts::wire::ScheduleAnswer>, ApiError> {
    let schedule_id = resolve_schedule_id(&id)?;
    // A caller's door: the host's own schedule is refused as an id that
    // names nothing, before anything is written.
    state
        .schedule_service
        .get_at_callers_door(&schedule_id)
        .await
        .map_err(schedule_error_to_api)?;
    state
        .schedule_service
        .delete(&schedule_id)
        .await
        .map(|schedule| meerkat_contracts::wire::ScheduleAnswer::written(&schedule))
        .map(Json)
        .map_err(schedule_error_to_api)
}

async fn list_schedule_occurrences(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<meerkat_contracts::wire::ScheduleOccurrencesAnswer>, ApiError> {
    let schedule_id = resolve_schedule_id(&id)?;
    // Of the host's own schedule a caller reads what it reads of an id that
    // names nothing: no occurrence.
    if !state.schedule_service.host_owned_runnables().is_empty()
        && let Ok(schedule) = state.schedule_service.get(&schedule_id).await
        && state.schedule_service.is_host_owned(&schedule)
    {
        return Ok(Json(
            meerkat_contracts::wire::ScheduleOccurrencesAnswer::from_domain(&[]),
        ));
    }
    state
        .schedule_service
        .list_occurrences(&schedule_id)
        .await
        .map(|occurrences| {
            Json(meerkat_contracts::wire::ScheduleOccurrencesAnswer::from_domain(&occurrences))
        })
        .map_err(schedule_error_to_api)
}

/// List sessions in the active realm.
async fn list_sessions(
    State(state): State<AppState>,
    Query(query): Query<ListSessionsQuery>,
) -> Result<Json<meerkat_contracts::wire::ListSessionsResult>, ApiError> {
    let label_filters = parse_label_filters(query.label).map_err(ApiError::BadRequest)?;

    let sessions = state
        .session_service
        .list(meerkat_core::service::SessionQuery {
            limit: query.limit,
            offset: query.offset,
            labels: label_filters,
        })
        .await
        .map_err(|e| ApiError::Internal(format!("Failed to list sessions: {e}")))?;

    let wire_sessions: Vec<meerkat_contracts::WireSessionSummary> = sessions
        .into_iter()
        .map(|s| {
            let session_ref = format_session_ref(&state.realm, &s.session_id);
            let mut wire = meerkat_contracts::WireSessionSummary::from(s);
            wire.session_ref = Some(session_ref);
            wire
        })
        .collect();

    Ok(Json(meerkat_contracts::wire::ListSessionsResult {
        sessions: wire_sessions,
    }))
}

/// Get session details
async fn get_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<SessionDetailsResponse>, ApiError> {
    let session_id = resolve_session_id_for_state(&id, &state)?;

    let view = state
        .session_service
        .read(&session_id)
        .await
        .map_err(|e| match e {
            SessionError::NotFound { .. } => ApiError::NotFound(format!("Session not found: {id}")),
            _ => ApiError::Internal(format!("{e}")),
        })?;

    let created_at: DateTime<Utc> = view.state.created_at.into();
    let updated_at: DateTime<Utc> = view.state.updated_at.into();

    Ok(Json(SessionDetailsResponse {
        session_id: view.state.session_id.to_string(),
        session_ref: format_session_ref(&state.realm, &view.state.session_id),
        created_at: created_at.to_rfc3339(),
        updated_at: updated_at.to_rfc3339(),
        message_count: view.state.message_count,
        total_tokens: view.billing.total_tokens,
        labels: view.state.labels,
    }))
}

/// Get full session history.
async fn get_session_history(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<SessionHistoryQuery>,
) -> Result<Json<meerkat_contracts::WireSessionHistory>, ApiError> {
    let session_id = resolve_session_id_for_state(&id, &state)?;
    let history = state
        .session_service
        .read_history(
            &session_id,
            meerkat_core::service::SessionHistoryQuery {
                offset: query.offset.unwrap_or(0),
                limit: query.limit,
            },
        )
        .await
        .map_err(|e| match e {
            SessionError::NotFound { .. } => ApiError::NotFound(format!("Session not found: {id}")),
            SessionError::PersistenceDisabled => {
                ApiError::BadRequest(format!("Session history is unavailable for session: {id}"))
            }
            _ => ApiError::Internal(format!("{e}")),
        })?;

    let mut wire: meerkat_contracts::WireSessionHistory = history.into();
    wire.session_ref = Some(format_session_ref(&state.realm, &session_id));
    Ok(Json(wire))
}

/// Query of `GET /sessions/{id}/no_action_record`.
#[derive(Debug, Default, serde::Deserialize)]
struct NoActionRecordQuery {
    /// The run the caller asks about: the record is answered only if it is
    /// that run's.
    #[serde(default)]
    run_id: Option<String>,
}

/// Get the session's no-action record: the id and the reason of a run that
/// ended by declaring no action. `record` is `null` when nothing is on
/// record; with `run_id`, only that run's record is answered.
async fn get_session_no_action_record(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<NoActionRecordQuery>,
) -> Result<Json<meerkat_contracts::SessionNoActionRecordResult>, ApiError> {
    let session_id = resolve_session_id_for_state(&id, &state)?;
    let asked_run = query
        .run_id
        .as_deref()
        .map(uuid::Uuid::parse_str)
        .transpose()
        .map_err(|error| ApiError::BadRequest(format!("run_id is not a run id: {error}")))?
        .map(meerkat_core::lifecycle::RunId);
    let record = state
        .session_service
        .read_no_action_record(&session_id)
        .await
        .map_err(|e| match e {
            SessionError::NotFound { .. } => ApiError::NotFound(format!("Session not found: {id}")),
            _ => ApiError::Internal(format!("{e}")),
        })?;

    Ok(Json(
        meerkat_contracts::SessionNoActionRecordResult::from_record_for(record, asked_run.as_ref()),
    ))
}

/// Interrupt an in-flight turn on a session.
/// Typed REST classes for a run-stop mechanism failure (a stale run is the
/// `not_current` receipt, never an error, so none of these is a stale stop).
fn stop_run_driver_error_to_api(error: meerkat_runtime::RuntimeDriverError) -> ApiError {
    match error {
        meerkat_runtime::RuntimeDriverError::ValidationFailed { reason } => {
            ApiError::BadRequest(reason)
        }
        meerkat_runtime::RuntimeDriverError::NotFound { .. }
        | meerkat_runtime::RuntimeDriverError::Destroyed => {
            ApiError::NotFound(format!("run stop target is gone: {error}"))
        }
        meerkat_runtime::RuntimeDriverError::NotReady { .. }
        | meerkat_runtime::RuntimeDriverError::StaleAuthority { .. }
        | meerkat_runtime::RuntimeDriverError::UnregisterInProgress { .. }
        | meerkat_runtime::RuntimeDriverError::RuntimeStopInProgress { .. } => {
            ApiError::Conflict(format!("run stop refused: {error}"))
        }
        other => ApiError::Internal(format!("Failed to stop run: {other}")),
    }
}

/// Run-fenced Stop: stop the exact run and terminalize every contributor
/// bound to it. A stale run id is the `not_current` receipt, never an error.
async fn stop_session_run(
    State(state): State<AppState>,
    Path((id, run_id)): Path<(String, String)>,
    Json(request): Json<meerkat_contracts::StopRunRequest>,
) -> Result<Json<meerkat_contracts::StopRunResult>, ApiError> {
    let session_id = resolve_session_id_for_state(&id, &state)?;
    let run_id = meerkat::surface::parse_wire_run_id(&run_id).map_err(ApiError::BadRequest)?;
    // Same presence classification as the interrupt route: an unknown or
    // archived session is 404, not a `not_current` receipt.
    if matches!(
        interrupt_noop_target(&state, &session_id).await?,
        InterruptNoopTarget::Missing
    ) {
        return Err(ApiError::NotFound(format!(
            "Session not found: {session_id}"
        )));
    }
    let receipt = state
        .runtime_adapter
        .stop_run(&session_id, &run_id, request.reason)
        .await
        .map_err(stop_run_driver_error_to_api)?;
    let receipt = meerkat::surface::wire_run_stop_receipt(&receipt).map_err(ApiError::Internal)?;
    Ok(Json(meerkat_contracts::StopRunResult {
        session_id: session_id.to_string(),
        receipt,
    }))
}

async fn interrupt_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<meerkat_contracts::wire::InterruptResult>, ApiError> {
    let session_id = resolve_session_id_for_state(&id, &state)?;
    let result = match state
        .runtime_adapter
        .hard_cancel_current_run(&session_id, "REST session interrupt")
        .await
    {
        Ok(()) => meerkat_runtime::resolve_user_interrupt_public_result(
            meerkat_runtime::UserInterruptObservation::Accepted,
            true,
            false,
        ),
        Err(meerkat_runtime::RuntimeDriverError::NotReady {
            state:
                observed_state @ (meerkat_runtime::RuntimeState::Idle
                | meerkat_runtime::RuntimeState::Attached),
        }) => meerkat_runtime::resolve_user_interrupt_public_result(
            meerkat_runtime::UserInterruptObservation::NotReady(observed_state),
            true,
            false,
        ),
        Err(meerkat_runtime::RuntimeDriverError::NotReady {
            state: meerkat_runtime::RuntimeState::Destroyed,
        })
        | Err(meerkat_runtime::RuntimeDriverError::Destroyed) => {
            let target_present = matches!(
                interrupt_noop_target(&state, &session_id).await?,
                InterruptNoopTarget::Present
            );
            meerkat_runtime::resolve_user_interrupt_public_result(
                meerkat_runtime::UserInterruptObservation::Destroyed,
                target_present,
                false,
            )
        }
        Err(meerkat_runtime::RuntimeDriverError::NotFound { .. }) => {
            meerkat_runtime::resolve_user_interrupt_public_result(
                meerkat_runtime::UserInterruptObservation::Destroyed,
                false,
                false,
            )
        }
        Err(meerkat_runtime::RuntimeDriverError::NotReady { state }) => {
            meerkat_runtime::resolve_user_interrupt_public_result(
                meerkat_runtime::UserInterruptObservation::NotReady(state),
                true,
                false,
            )
        }
        Err(e) => {
            return Err(ApiError::Internal(format!(
                "Failed to interrupt session: {e}"
            )));
        }
    }
    .map_err(|e| ApiError::Internal(format!("Failed to classify interrupt result: {e}")))?;

    match result {
        meerkat_runtime::UserInterruptPublicResult::Interrupted => Ok(Json(
            meerkat_contracts::wire::InterruptResult::from_outcome(
                session_id.to_string(),
                meerkat_contracts::wire::WireInterruptOutcome::Interrupted,
            ),
        )),
        // #348: a staged-session interrupt is a typed no-op terminal — report it
        // honestly rather than claiming a live run was interrupted. RPC and
        // REST share the generated `InterruptResult` wire contract (K17).
        meerkat_runtime::UserInterruptPublicResult::StagedNoop => Ok(Json(
            meerkat_contracts::wire::InterruptResult::from_outcome(
                session_id.to_string(),
                meerkat_contracts::wire::WireInterruptOutcome::StagedNoop,
            ),
        )),
        meerkat_runtime::UserInterruptPublicResult::NotFound => {
            Err(ApiError::NotFound(format!("Session not found: {id}")))
        }
        meerkat_runtime::UserInterruptPublicResult::SessionBusy => Err(ApiError::Conflict(
            "Session is still being materialized and cannot be interrupted yet".to_string(),
        )),
        meerkat_runtime::UserInterruptPublicResult::Conflict => Err(ApiError::Conflict(
            "Session is not interruptible in its current runtime state".to_string(),
        )),
    }
}

/// Archive (remove) a session.
async fn archive_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let session_id = resolve_session_id_for_state(&id, &state)?;
    match archive_session_with_runtime_cleanup(state.clone(), session_id.clone()).await {
        Ok(()) => Ok(Json(json!({
            "session_id": session_id.to_string(),
            "archived": true
        }))),
        Err(error) => Err(archive_session_error_to_api_error(&id, error)),
    }
}

fn archive_session_error_to_api_error(id: &str, error: SessionError) -> ApiError {
    if let Some(unavailable) = session_runtime_unavailable_api_error(&error) {
        return unavailable;
    }
    if let Some(busy) = session_busy_api_error(&error) {
        return busy;
    }
    if let Some(held) = session_durable_hold_api_error(&error) {
        return held;
    }
    match error {
        SessionError::NotFound { .. } => ApiError::NotFound(format!("Session not found: {id}")),
        SessionError::FailedWithData { message, data } => ApiError::InternalWithData {
            message: format!("Failed to archive session: {message}"),
            code: data
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("INTERNAL_ERROR")
                .to_string(),
            details: data,
        },
        other => ApiError::Internal(format!("Failed to archive session: {other}")),
    }
}

/// Cancel a tracked in-flight request.
async fn cancel_request(
    State(state): State<AppState>,
    Path(request_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    use meerkat::surface::CancelOutcome;
    match state.request_executor.cancel_request(&request_id).await {
        CancelOutcome::Cancelled | CancelOutcome::AlreadyCancelled => Ok(Json(json!({
            "request_id": request_id,
            "cancelled": true
        }))),
        CancelOutcome::AlreadyPublished | CancelOutcome::AlreadyCompleted => {
            // Committed work cannot be revoked; caller already observed (or
            // will observe) the terminal response on the original request.
            Ok(Json(json!({
                "request_id": request_id,
                "cancelled": false,
                "reason": "already_terminal"
            })))
        }
        CancelOutcome::NotFound => Err(ApiError::NotFound(format!(
            "request not found: {request_id}"
        ))),
        CancelOutcome::AuthorityRejected => Err(ApiError::Internal(format!(
            "generated request authority rejected cancellation for request: {request_id}"
        ))),
    }
}

fn system_context_error_to_api(err: SessionControlError) -> ApiError {
    match err {
        SessionControlError::Session(SessionError::NotFound { .. }) => {
            ApiError::NotFound("Session not found".to_string())
        }
        SessionControlError::Session(other) => ApiError::Internal(other.to_string()),
        SessionControlError::Authorization(error) => ApiError::OperationAuthorization(error),
        SessionControlError::Review(refusal) => ApiError::OperationReview(refusal),
        SessionControlError::InvalidRequest { message } => ApiError::BadRequest(message),
        SessionControlError::Conflict { key, .. } => ApiError::Conflict(format!(
            "system-context idempotency conflict for key '{key}'"
        )),
    }
}

/// Append one ordinary durable ordered System message to a session.
async fn append_system_context(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<AppendSystemContextRequest>,
) -> Result<Json<Value>, ApiError> {
    let session_id = resolve_session_id_for_state(&id, &state)?;
    let svc_req = SvcAppendSystemContextRequest {
        content: req.content,
        source: req.source,
        idempotency_key: req.idempotency_key,
    };
    let result = state
        .session_service
        .append_system_context(&session_id, svc_req)
        .await
        .map_err(system_context_error_to_api)?;
    Ok(Json(json!({
        "session_id": session_id.to_string(),
        "status": result.status,
    })))
}

/// Explicitly replace one durable keyed system-prompt slot.
async fn update_system_prompt(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<SystemPromptUpdateRequest>,
) -> Result<Json<SystemPromptUpdateResult>, ApiError> {
    let session_id = resolve_session_id_for_state(&id, &state)?;
    #[cfg(feature = "mob")]
    if state.mob_state.owns_live_bridge_session(&session_id).await
        || state
            .mob_state
            .owns_service_reported_bridge_session(&session_id)
            .await
        || state
            .mob_state
            .owns_persisted_bridge_session(&session_id)
            .await
    {
        return Err(ApiError::BadRequest(
            "mob-owned system prompts must be updated through the mob owner".to_string(),
        ));
    }
    state
        .session_service
        .update_system_prompt(&session_id, req)
        .await
        .map(Json)
        .map_err(|error| match error {
            SessionError::NotFound { .. } => ApiError::NotFound("Session not found".to_string()),
            SessionError::Busy { .. } => ApiError::Conflict("Session has active work".to_string()),
            other => ApiError::BadRequest(other.to_string()),
        })
}

/// A session-keyed live operation on a session no runtime registration
/// serves asks the session's owner first: a mob that holds the session's
/// member dormant wakes it ([`meerkat_core::session_owner_wake`]), so this
/// surface never registers a member's session on its own. A session no owner
/// holds, or one its owner no longer binds, proceeds as before.
async fn wake_session_owner_if_unserved(
    state: &AppState,
    session_id: &SessionId,
) -> Result<(), ApiError> {
    if state.runtime_adapter.contains_session(session_id).await {
        return Ok(());
    }
    match meerkat_core::session_owner_wake::SessionOwnerWakeRegistry::global()
        .wake(session_id)
        .await
    {
        None | Some(Ok(_)) => Ok(()),
        Some(Err(error)) => Err(create_session_error_to_api(error)),
    }
}

/// Continue an existing session. Extracts the optional request-lifecycle
/// context from `X-Meerkat-Request-Id`, runs the typed inner body, and routes
/// the `RequestTerminal` outcome through the canonical surface request
/// executor seam.
async fn continue_session(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: axum::http::HeaderMap,
    Json(req): Json<ContinueSessionRequest>,
) -> Result<Json<SessionResponse>, ApiError> {
    let req_ctx = extract_request_context(&headers, &state.request_executor)?;
    let executor = state.request_executor.clone();
    let outcome = Box::pin(continue_session_inner(&state, &id, req, req_ctx.clone())).await;
    with_request_lifecycle(&executor, req_ctx, outcome).await
}

/// Continue an existing session (typed-terminal inner body).
async fn continue_session_inner(
    state: &AppState,
    id: &str,
    req: ContinueSessionRequest,
    req_ctx: Option<RequestContext>,
) -> RequestTerminal<Result<Json<SessionResponse>, ApiError>> {
    if let Err(e) = validate_public_peer_meta(req.peer_meta.as_ref()) {
        return RequestTerminal::RespondWithoutPublish(Err(e));
    }
    let (continue_provider_params, continue_claims_reasoning_effort) =
        match continue_session_build_provider_params(&req) {
            Ok(v) => v,
            Err(e) => return RequestTerminal::RespondWithoutPublish(Err(e)),
        };
    let path_session_id = match resolve_session_id_for_state(id, state) {
        Ok(v) => v,
        Err(e) => return RequestTerminal::RespondWithoutPublish(Err(e)),
    };
    let body_session_id = match resolve_session_id_for_state(&req.session_id, state) {
        Ok(v) => v,
        Err(e) => return RequestTerminal::RespondWithoutPublish(Err(e)),
    };
    if body_session_id != path_session_id {
        return RequestTerminal::RespondWithoutPublish(Err(ApiError::BadRequest(format!(
            "Session ID mismatch: path={} body={}",
            id, req.session_id
        ))));
    }
    let session_id = body_session_id;

    let keep_alive_override = match resolve_keep_alive(req.keep_alive) {
        Ok(v) => v,
        Err(e) => return RequestTerminal::RespondWithoutPublish(Err(e)),
    };
    let skill_references = match canonical_skill_keys_for_state(state, req.skill_refs.clone()).await
    {
        Ok(v) => v,
        Err(e) => return RequestTerminal::RespondWithoutPublish(Err(e)),
    };

    // Early cancel check — before any stateful work.
    if let Some(ctx) = req_ctx.as_ref()
        && ctx.cancel_already_requested()
    {
        return RequestTerminal::RespondWithoutPublish(Err(ApiError::RequestCancelled {
            details: None,
        }));
    }

    // A dormant mob member's session is woken by its owner before this
    // surface would register or rebuild the session on its own (and before
    // any session lock: the member's wake resumes the session itself).
    if let Err(error) = wake_session_owner_if_unserved(state, &session_id).await {
        return RequestTerminal::RespondWithoutPublish(Err(error));
    }

    // Set up event forwarding: caller channel -> broadcast
    let (caller_event_tx, caller_event_rx) = mpsc::channel::<EventEnvelope<AgentEvent>>(100);
    let forward_task = spawn_event_forwarder(
        caller_event_rx,
        state.event_tx.clone(),
        session_id.clone(),
        req.verbose,
    );

    // A continue may queue behind the session's running durable run, whose
    // provisional tail stands ahead of the committed snapshot: the archive and
    // help-session checks read that snapshot.
    let loaded_session = match state
        .session_service
        .load_committed_session_tolerating_tail(&session_id)
        .await
    {
        Ok(v) => v,
        Err(e) => {
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(ApiError::Internal(format!(
                "Failed to load session: {e}"
            ))));
        }
    };
    if let Some(session) = loaded_session.as_ref() {
        match session_archived_by_authority(state, &session_id, session).await {
            Ok(true) => {
                let cleanup_result =
                    discard_and_cleanup_archived_session_runtime(state, &session_id).await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                if let Err(error) = cleanup_result {
                    return RequestTerminal::RespondWithoutPublish(Err(ApiError::Internal(
                        format!(
                            "session {session_id} is archived but required runtime cleanup failed: {error}"
                        ),
                    )));
                }
                return RequestTerminal::RespondWithoutPublish(Err(ApiError::NotFound(format!(
                    "Session not found: {session_id}"
                ))));
            }
            Ok(false) => {}
            Err(err) => {
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(ApiError::Internal(format!(
                    "Failed to load session archive state: {err}"
                ))));
            }
        }
    }
    // A help session continues only on the live session its help entry point
    // built, where its help tools are: a rebuild, or a continue that would
    // recover it from storage, is refused before any input is admitted or
    // any tool is composed.
    if let Some(refusal) = loaded_session
        .as_ref()
        .and_then(|session| meerkat::help::HelpSessionNotResumable::check(session).err())
    {
        let live = matches!(
            state.session_service.has_live_session(&session_id).await,
            Ok(true)
        );
        if rest_continue_requires_rebuild(&req) || !live {
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(ApiError::BadRequestWithData {
                message: refusal.to_string(),
                code: "SESSION_NOT_RUNNING".to_string(),
                details: refusal.data(),
            }));
        }
    }
    let mut turn_prompt = req.prompt.clone();

    let adapter = state.runtime_adapter.clone();
    let final_result = if rest_continue_requires_rebuild(&req) {
        let runtime_registration_lock = rest_runtime_registration_lock(state, &session_id);
        let runtime_registration_guard = runtime_registration_lock.mutex().lock().await;
        let runtime_was_registered = state.runtime_adapter.contains_session(&session_id).await;
        // The session defaults come from the committed snapshot, which a
        // running durable run's provisional tail does not change.
        let session = match state
            .session_service
            .load_committed_session_tolerating_tail(&session_id)
            .await
        {
            Ok(Some(session)) => {
                match session_archived_by_authority(state, &session_id, &session).await {
                    Ok(true) => {
                        let error = unregister_rest_runtime_after_api_error_locked(
                            state,
                            &session_id,
                            runtime_was_registered,
                            ApiError::NotFound(format!("Session not found: {session_id}")),
                        )
                        .await;
                        drop(caller_event_tx);
                        drain_event_forwarder(&session_id, forward_task).await;
                        return RequestTerminal::RespondWithoutPublish(Err(error));
                    }
                    Ok(false) => session,
                    Err(err) => {
                        let error = unregister_rest_runtime_after_api_error_locked(
                            state,
                            &session_id,
                            runtime_was_registered,
                            ApiError::Internal(format!(
                                "Failed to load session archive state: {err}"
                            )),
                        )
                        .await;
                        drop(caller_event_tx);
                        drain_event_forwarder(&session_id, forward_task).await;
                        return RequestTerminal::RespondWithoutPublish(Err(error));
                    }
                }
            }
            Ok(None) => {
                let error = unregister_rest_runtime_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    ApiError::NotFound(format!("Session not found: {session_id}")),
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
            Err(err) => {
                let error = unregister_rest_runtime_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    ApiError::Internal(format!("Failed to load session: {err}")),
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
        };
        let session_defaults =
            match meerkat_core::session_recovery::SessionDefaults::from_session(&session) {
                Ok(defaults) => defaults,
                Err(error) => {
                    let error = unregister_rest_runtime_after_api_error_locked(
                        state,
                        &session_id,
                        runtime_was_registered,
                        ApiError::Internal(error.to_string()),
                    )
                    .await;
                    drop(caller_event_tx);
                    drain_event_forwarder(&session_id, forward_task).await;
                    return RequestTerminal::RespondWithoutPublish(Err(error));
                }
            };
        let stored_metadata = session_defaults.metadata.clone();
        let keep_alive = match keep_alive_override {
            Some(val) => val,
            None => stored_metadata.keep_alive,
        };
        if let Err(error) = validate_effective_keep_alive(keep_alive) {
            let error = unregister_rest_runtime_after_api_error_locked(
                state,
                &session_id,
                runtime_was_registered,
                error,
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
        let effective_comms_name = req
            .comms_name
            .clone()
            .or_else(|| stored_metadata.comms_name.clone());
        if keep_alive
            && effective_comms_name
                .as_ref()
                .is_none_or(|name| name.trim().is_empty())
        {
            let error = unregister_rest_runtime_after_api_error_locked(
                state,
                &session_id,
                runtime_was_registered,
                ApiError::BadRequest("keep_alive requires comms_name".to_string()),
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
        let rebuild_admission = match state
            .session_service
            .reserve_runtime_turn_admission(&session_id)
            .await
        {
            Ok(admission) => admission,
            Err(err) => {
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(ApiError::Conflict(
                    err.to_string(),
                )));
            }
        };
        #[cfg(feature = "mcp")]
        if let Err(e) = apply_mcp_boundary_to_turn_prompt(
            state,
            &session_id,
            &caller_event_tx,
            &mut turn_prompt,
        )
        .await
        {
            let error = unregister_rest_runtime_after_api_error_locked(
                state,
                &session_id,
                runtime_was_registered,
                e,
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
        let bindings = match state
            .runtime_adapter
            .prepare_bindings(session_id.clone())
            .await
        {
            Ok(v) => v,
            Err(e) => {
                let message = format!("failed to prepare runtime bindings: {e}");
                let error = unregister_rest_runtime_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    ApiError::Internal(message),
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
        };
        let llm_binding = match meerkat_core::session_recovery::resolve_resume_llm_binding(
            stored_metadata.provider,
            stored_metadata.self_hosted_server_id.clone(),
            req.model.as_deref(),
            req.provider,
        ) {
            Ok(binding) => binding,
            Err(e) => {
                let error = unregister_rest_runtime_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    ApiError::BadRequest(e.to_string()),
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
        };
        let auth_binding_override = req.auth_binding.clone().map(Into::into);
        let mut build = SessionBuildOptions {
            model_fallback: None,
            tool_access_policy: None,
            declared_tool_restriction: None,
            tool_dispatch_admission: None,
            application_tool_policy: meerkat_core::ApplicationToolPolicyBinding::Unmanaged,
            tool_consequence_policy_registry: None,
            custom_models: std::collections::BTreeMap::new(),
            image_generation_provider: None,
            auto_compact_threshold_override: None,
            compaction_curator_override: None,
            provider: llm_binding.provider,
            override_comms: Default::default(),
            self_hosted_server_id: llm_binding.self_hosted_server_id,
            output_schema: req.output_schema.clone(),
            structured_output_retries: req.structured_output_retries,
            hooks_override: req.hooks_override.clone().unwrap_or_default(),
            comms_name: req.comms_name.clone(),
            peer_meta: req.peer_meta.clone(),
            resume_session: Some(session),
            resume_session_intent: meerkat_core::SessionBuildIntent::Resume,
            budget_limits: None,
            provider_params: continue_provider_params,
            external_tools: None,
            // The session service decides hosting when it creates the actor.
            hosting: meerkat_core::session_hosting::SessionHostingIntent::default(),
            mcp_servers: Vec::new(),
            refused_mcp_servers: Vec::new(),
            recoverable_tool_defs: None,
            llm_client_override: state
                .llm_client_override
                .clone()
                .map(encode_llm_client_override_for_service),
            mcp_auth_resolver_override: None,
            session_comms_runtime_override: None,
            prepared_controller: None,
            host_prompt_sections: Default::default(),
            agent_llm_client_decorator: None,
            override_builtins: ToolCategoryOverride::Inherit,
            override_shell: ToolCategoryOverride::Inherit,
            override_memory: ToolCategoryOverride::Inherit,
            override_schedule: ToolCategoryOverride::Inherit,
            override_workgraph: ToolCategoryOverride::Inherit,
            override_mob: ToolCategoryOverride::Inherit,
            override_image_generation: ToolCategoryOverride::Inherit,
            override_web_search: ToolCategoryOverride::from_override(req.enable_web_search),
            schedule_tools: None,
            workgraph_tools: None,
            workgraph_namespace_grant: None,
            host_tools: None,
            mob_tool_authority_context: None,
            preload_skills: None,
            realm_id: Some(state.realm.clone()),
            instance_id: state.instance_id.clone(),
            backend: meerkat_core::RecoveryBackendKind::parse(&state.backend),
            config_generation: state.config_runtime.get().await.ok().map(|s| s.generation),
            auth_binding: auth_binding_override.clone(),
            mob_member_binding: None,
            mob_incarnation: None,
            keep_alive,
            checkpointer: None,
            silent_comms_intents: Vec::new(),
            max_inline_peer_notifications: None,
            app_context: None,
            fork_source: None,
            prompt_context_fork_source: None,
            additional_instructions: None,
            initial_metadata_entries: std::collections::BTreeMap::new(),
            initial_tool_filter: None,
            initial_tool_visibility_state: None,
            shell_env: None,
            shell_timeout_secs: None,
            resume_override_mask: ResumeOverrideMask {
                model: req.model.is_some(),
                provider: llm_binding.provider_overridden,
                auth_binding: auth_binding_override.is_some(),
                max_tokens: req.max_tokens.is_some(),
                structured_output_retries: req.structured_output_retries.is_some(),
                // A request that sets or clears the level decides it; the
                // session's other recorded params stay.
                reasoning_effort: continue_claims_reasoning_effort,
                keep_alive: keep_alive_override.is_some(),
                comms_name: req.comms_name.is_some(),
                peer_meta: req.peer_meta.is_some(),
                override_web_search: req.enable_web_search.is_some(),
                ..Default::default()
            },
            call_timeout_override: Default::default(),
            blob_store_override: None,
            mob_tools: None,
            runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
            initial_turn_metadata: None,
            initial_work_authorization: None,
            grant_gated_tools: None,
            grant_gated_tools_where_mounted: None,
        };
        build.apply_generated_create_only_mob_operator_access(ToolCategoryOverride::Inherit);
        let model = match req.model.clone() {
            Some(model) => model,
            // No caller-pinned model: same canonical default-model ladder
            // over the CURRENT config as POST /sessions (the resume mask
            // keeps the persisted model authoritative unless overridden).
            None => match resolve_default_model(state).await {
                Ok(model) => model,
                Err(e) => {
                    let error = unregister_rest_runtime_after_api_error_locked(
                        state,
                        &session_id,
                        runtime_was_registered,
                        e,
                    )
                    .await;
                    drop(caller_event_tx);
                    drain_event_forwarder(&session_id, forward_task).await;
                    return RequestTerminal::RespondWithoutPublish(Err(error));
                }
            },
        };
        let create_req = SvcCreateSessionRequest {
            injected_context: Vec::new(),
            model,
            prompt: turn_prompt.clone(),
            // A continue request authors an ordinary ordered System at the
            // admitted turn boundary. Rebuild materialization only restores
            // persisted build intent; it must not consume the turn message.
            system_prompt: meerkat::SystemPromptOverride::Inherit,
            max_tokens: req.max_tokens.or(Some(state.max_tokens)),
            event_tx: Some(caller_event_tx.clone()),
            initial_turn: InitialTurnPolicy::Defer,
            deferred_prompt_policy: DeferredPromptPolicy::Discard,
            build: Some(build),
            labels: None,
        };
        let create_provider = create_req.build.as_ref().and_then(|build| build.provider);
        let validation_identity =
            match resolve_validation_identity_for_state(state, &create_req.model, create_provider)
                .await
            {
                Ok(identity) => identity,
                Err(err) => {
                    let error = unregister_rest_runtime_after_api_error_locked(
                        state,
                        &session_id,
                        runtime_was_registered,
                        ApiError::BadRequest(err),
                    )
                    .await;
                    drop(caller_event_tx);
                    drain_event_forwarder(&session_id, forward_task).await;
                    return RequestTerminal::RespondWithoutPublish(Err(error));
                }
            };
        if let Err(err) =
            validate_prompt_video_input_for_state(state, &create_req.prompt, &validation_identity)
                .await
        {
            let error = unregister_rest_runtime_after_api_error_locked(
                state,
                &session_id,
                runtime_was_registered,
                prompt_video_input_error_to_api(err),
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
        let actor_witness_slot = meerkat::LiveSessionActorWitnessSlot::default();
        let create_result = match state
            .session_service
            .create_session_with_reserved_admission_and_actor_witness(
                create_req,
                rebuild_admission,
                &actor_witness_slot,
            )
            .await
        {
            Ok(v) => v,
            Err(e) => {
                // A level the rebuilt session's route refuses is the
                // caller's request, answered as the create answers it; so
                // is a model the account behind the route does not serve. A
                // rebuild that provider authentication prevented keeps the
                // answer it had (HTTP 500 `INTERNAL_ERROR`) and carries the
                // typed failure as details.
                let rebuild_error = reasoning_effort_refused_api_error(&e)
                    .or_else(|| account_model_refused_api_error(&e))
                    .unwrap_or_else(|| {
                        let message = format!("Failed to rebuild session: {e}");
                        provider_auth_api_error(&e, "INTERNAL_ERROR", message.clone())
                            .unwrap_or(ApiError::Internal(message))
                    });
                let error = unregister_rest_runtime_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    rebuild_error,
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
        };

        let rebuild_unpublished_cleanup_requested =
            Arc::new(std::sync::atomic::AtomicBool::new(false));

        // Rebuilt session now exists; discard that live rebuild if cancel
        // fires before the turn starts. Until admission returns an InputId,
        // this request owns no session run that it may interrupt.
        if let Some(ctx) = req_ctx.as_ref() {
            let cleanup_state = state.clone();
            let cleanup_sid = session_id.clone();
            let cleanup_runtime_was_registered = runtime_was_registered;
            let cleanup_requested = Arc::clone(&rebuild_unpublished_cleanup_requested);
            ctx.set_unpublished_cleanup(request_action(move || {
                let state = cleanup_state.clone();
                let sid = cleanup_sid.clone();
                let cleanup_requested = Arc::clone(&cleanup_requested);
                async move {
                    cleanup_requested.store(true, std::sync::atomic::Ordering::Release);
                    if let Err(error) =
                        discard_rebuilt_rest_session(&state, &sid, cleanup_runtime_was_registered)
                            .await
                    {
                        tracing::error!(
                            session_id = %sid,
                            error = %error,
                            "REST unpublished rebuild cleanup failed; registered runtime retains retry ownership"
                        );
                    }
                }
            }));

            if ctx.cancel_already_requested() {
                let error = discard_rebuilt_rest_session_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    ApiError::RequestCancelled { details: None },
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
        }

        #[cfg(feature = "comms")]
        {
            let comms_rt = state.session_service.comms_runtime(&session_id).await;
            if let Err(error) = adapter
                .update_peer_ingress_context(&session_id, keep_alive, comms_rt)
                .await
            {
                let error = discard_rebuilt_rest_session_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    ApiError::Internal(format!("failed to update peer ingress context: {error}")),
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
        }
        if let Err(error) = ensure_rest_session_runtime_executor_for_actor_slot(
            state,
            &create_result.session_id,
            actor_witness_slot,
        )
        .await
        {
            let error = discard_rebuilt_rest_session_after_api_error_locked(
                state,
                &session_id,
                runtime_was_registered,
                runtime_executor_attach_error_to_api(error),
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
        let input = meerkat_runtime::Input::Prompt(
            meerkat_runtime::PromptInput::from_content_input(
                turn_prompt.clone(),
                Some(
                    meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                        keep_alive: resolve_turn_keep_alive_policy(keep_alive_override),
                        skill_references: skill_references.clone(),
                        system_prompts: rest_continue_system_prompts(&req),
                        turn_tool_overlay: req
                            .turn_tool_overlay
                            .clone()
                            .map(meerkat_core::service::TurnToolOverlay::from),
                        additional_instructions: resolve_turn_additional_instructions(
                            req.additional_instructions.clone(),
                        ),
                        transient_turn_context: req.transient_turn_context.clone(),
                        ..Default::default()
                    },
                ),
            )
            .with_injected_context(req.injected_context.clone().unwrap_or_default()),
        );
        // Final cancel recheck before submitting input.
        if let Some(ctx) = req_ctx.as_ref()
            && ctx.cancel_already_requested()
        {
            let error = discard_rebuilt_rest_session_after_api_error_locked(
                state,
                &session_id,
                runtime_was_registered,
                ApiError::RequestCancelled { details: None },
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
        let (outcome, handle) = match adapter
            .accept_input_with_completion(&create_result.session_id, input)
            .await
        {
            Ok(pair) => pair,
            Err(err) => {
                let error = discard_rebuilt_rest_session_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    ApiError::Internal(err.to_string()),
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
        };
        if let meerkat_runtime::AcceptOutcome::Accepted { input_id, .. } = &outcome
            && let Some(ctx) = req_ctx.as_ref()
        {
            let _ = install_exact_rest_input_cancel(
                ctx,
                Arc::clone(&adapter),
                session_id.clone(),
                input_id.clone(),
            )
            .await;
        }
        drop(runtime_registration_guard);
        drop(runtime_registration_lock);
        let handle = handle.map(|handle| {
            let cleanup_state = state.clone();
            let cleanup_session_id = session_id.clone();
            let cleanup_requested = Arc::clone(&rebuild_unpublished_cleanup_requested);
            handle.with_resultful_completion_cleanup(move |completion| async move {
                let Ok(cleanup_observation) = completion else {
                    return Ok(());
                };
                if cleanup_requested.load(std::sync::atomic::Ordering::Acquire) {
                    discard_rebuilt_rest_session(
                        &cleanup_state,
                        &cleanup_session_id,
                        runtime_was_registered,
                    )
                    .await
                    .map_err(|error| rest_completion_cleanup_error(&cleanup_session_id, error))?;
                }
                cleanup_rest_runtime_after_completion_outcome(
                    &cleanup_state,
                    &cleanup_session_id,
                    cleanup_observation,
                )
                .await
                .map(|_| ())
                .map_err(|error| rest_completion_cleanup_error(&cleanup_session_id, error))
            })
        });
        completion_handle_to_api_result(
            "continue_rebuild",
            state,
            &outcome,
            handle,
            &session_id,
            &state.realm,
            false,
        )
        .await
    } else {
        let runtime_registration_lock = rest_runtime_registration_lock(state, &session_id);
        let runtime_registration_guard = runtime_registration_lock.mutex().lock().await;
        let runtime_was_registered = state.runtime_adapter.contains_session(&session_id).await;
        // The session defaults come from the committed snapshot, which a
        // running durable run's provisional tail does not change.
        let session = match state
            .session_service
            .load_committed_session_tolerating_tail(&session_id)
            .await
        {
            Ok(Some(session)) => {
                match session_archived_by_authority(state, &session_id, &session).await {
                    Ok(true) => {
                        let cleanup_result =
                            discard_and_cleanup_archived_session_runtime(state, &session_id).await;
                        drop(caller_event_tx);
                        drain_event_forwarder(&session_id, forward_task).await;
                        if let Err(error) = cleanup_result {
                            return RequestTerminal::RespondWithoutPublish(Err(
                                ApiError::Internal(format!(
                                    "session {session_id} is archived but required runtime cleanup failed: {error}"
                                )),
                            ));
                        }
                        return RequestTerminal::RespondWithoutPublish(Err(ApiError::NotFound(
                            format!("Session not found: {session_id}"),
                        )));
                    }
                    Ok(false) => session,
                    Err(err) => {
                        drop(caller_event_tx);
                        drain_event_forwarder(&session_id, forward_task).await;
                        return RequestTerminal::RespondWithoutPublish(Err(ApiError::Internal(
                            format!("Failed to load session archive state: {err}"),
                        )));
                    }
                }
            }
            Ok(None) => {
                let error = unregister_rest_runtime_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    ApiError::NotFound(format!("Session not found: {session_id}")),
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
            Err(err) => {
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(ApiError::Internal(format!(
                    "Failed to load session: {err}"
                ))));
            }
        };
        let session_defaults =
            match meerkat_core::session_recovery::SessionDefaults::from_session(&session) {
                Ok(defaults) => defaults,
                Err(error) => {
                    let error = unregister_rest_runtime_after_api_error_locked(
                        state,
                        &session_id,
                        runtime_was_registered,
                        ApiError::Internal(error.to_string()),
                    )
                    .await;
                    drop(caller_event_tx);
                    drain_event_forwarder(&session_id, forward_task).await;
                    return RequestTerminal::RespondWithoutPublish(Err(error));
                }
            };
        let stored_metadata = session_defaults.metadata;
        let keep_alive = match keep_alive_override {
            Some(val) => val,
            None => stored_metadata.keep_alive,
        };
        if let Err(error) = validate_effective_keep_alive(keep_alive) {
            let error = unregister_rest_runtime_after_api_error_locked(
                state,
                &session_id,
                runtime_was_registered,
                error,
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
        let effective_comms_name = req
            .comms_name
            .clone()
            .or_else(|| stored_metadata.comms_name.clone());
        if keep_alive
            && effective_comms_name
                .as_ref()
                .is_none_or(|name| name.trim().is_empty())
        {
            let error = unregister_rest_runtime_after_api_error_locked(
                state,
                &session_id,
                runtime_was_registered,
                ApiError::BadRequest("keep_alive requires comms_name".to_string()),
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
        #[cfg(feature = "comms")]
        let comms_rt = {
            let comms_rt = state.session_service.comms_runtime(&session_id).await;
            if keep_alive && comms_rt.is_none() {
                let error = unregister_rest_runtime_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    ApiError::BadRequest(
                        "keep_alive requires a session created with comms_name".to_string(),
                    ),
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
            comms_rt
        };

        let current_identity = stored_metadata.llm_identity();
        if let Err(err) =
            validate_prompt_video_input_for_state(state, &turn_prompt, &current_identity).await
        {
            let error = unregister_rest_runtime_after_api_error_locked(
                state,
                &session_id,
                runtime_was_registered,
                prompt_video_input_error_to_api(err),
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }

        if let Some(ctx) = req_ctx.as_ref() {
            // No input/run is owned until admission below. Cancellation before
            // that point only unwinds this request's exact preparation.
            if ctx.cancel_already_requested() {
                let error = unregister_rest_runtime_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    ApiError::RequestCancelled { details: None },
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
        }

        let mut pending_pre_admission = Some(
            match state
                .session_service
                .reserve_runtime_turn_admission(&session_id)
                .await
            {
                Ok(admission) => admission,
                Err(err) => {
                    let error = unregister_rest_runtime_after_api_error_locked(
                        state,
                        &session_id,
                        runtime_was_registered,
                        ApiError::Conflict(err.to_string()),
                    )
                    .await;
                    drop(caller_event_tx);
                    drain_event_forwarder(&session_id, forward_task).await;
                    return RequestTerminal::RespondWithoutPublish(Err(error));
                }
            },
        );
        // Recheck cancellation before any admitted side effects.
        if let Some(ctx) = req_ctx.as_ref()
            && ctx.cancel_already_requested()
        {
            let error = unregister_rest_runtime_after_api_error_locked(
                state,
                &session_id,
                runtime_was_registered,
                ApiError::RequestCancelled { details: None },
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
        // RuntimeTurnMetadata carries materialized keep_alive mutation; the
        // session service applies it after generated turn-admission feedback.
        #[cfg(feature = "mcp")]
        if let Err(e) = apply_mcp_boundary_to_turn_prompt(
            state,
            &session_id,
            &caller_event_tx,
            &mut turn_prompt,
        )
        .await
        {
            let error = unregister_rest_runtime_after_api_error_locked(
                state,
                &session_id,
                runtime_was_registered,
                e,
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
        let input = meerkat_runtime::Input::Prompt(
            meerkat_runtime::PromptInput::from_content_input(
                turn_prompt.clone(),
                Some(
                    meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                        keep_alive: resolve_turn_keep_alive_policy(keep_alive_override),
                        skill_references: skill_references.clone(),
                        system_prompts: rest_continue_system_prompts(&req),
                        turn_tool_overlay: req
                            .turn_tool_overlay
                            .clone()
                            .map(meerkat_core::service::TurnToolOverlay::from),
                        additional_instructions: resolve_turn_additional_instructions(
                            req.additional_instructions.clone(),
                        ),
                        transient_turn_context: req.transient_turn_context.clone(),
                        ..Default::default()
                    },
                ),
            )
            .with_injected_context(req.injected_context.clone().unwrap_or_default()),
        );
        let input_id = input.id().clone();
        let mut pre_admission_registration = None;
        if let Some(admission) = pending_pre_admission.take() {
            if let Err(err) = insert_rest_runtime_pre_admission(
                &state.runtime_pre_admissions,
                session_id.clone(),
                input_id.clone(),
                admission,
            )
            .await
            {
                let error = unregister_rest_runtime_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    ApiError::Conflict(err.to_string()),
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
            pre_admission_registration = Some(RestRuntimePreAdmissionRegistration::new(
                state.runtime_pre_admissions.clone(),
                session_id.clone(),
                input_id.clone(),
            ));
        }
        // Final cancel recheck before submitting input.
        if let Some(ctx) = req_ctx.as_ref()
            && ctx.cancel_already_requested()
        {
            discard_rest_runtime_pre_admission(
                &state.runtime_pre_admissions,
                &session_id,
                &input_id,
            )
            .await;
            if let Some(registration) = pre_admission_registration.take() {
                registration.disarm();
            }
            let error = unregister_rest_runtime_after_api_error_locked(
                state,
                &session_id,
                runtime_was_registered,
                ApiError::RequestCancelled { details: None },
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
        if let Err(error) =
            prepare_rest_session_runtime_executor_locked(state, &session_id, &input_id).await
        {
            discard_rest_runtime_pre_admission(
                &state.runtime_pre_admissions,
                &session_id,
                &input_id,
            )
            .await;
            if let Some(registration) = pre_admission_registration.take() {
                registration.disarm();
            }
            let error = unregister_rest_runtime_after_api_error_locked(
                state,
                &session_id,
                runtime_was_registered,
                runtime_executor_attach_error_to_api(error),
            )
            .await;
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }
        #[cfg(feature = "comms")]
        {
            if let Err(error) = adapter
                .update_peer_ingress_context(&session_id, keep_alive, comms_rt)
                .await
            {
                let error = unregister_rest_runtime_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    ApiError::Internal(format!("failed to update peer ingress context: {error}")),
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
        }
        let (outcome, handle, cleanup_result) = match adapter
            .accept_input_with_completion(&session_id, input)
            .await
        {
            Ok((outcome, handle)) => {
                let cleanup_result = match (&outcome, &handle) {
                    (
                        meerkat_runtime::AcceptOutcome::Accepted {
                            input_id: accepted_input_id,
                            ..
                        },
                        Some(_),
                    ) => {
                        if let Some(registration) = pre_admission_registration.as_mut() {
                            registration.track_input_id(accepted_input_id.clone());
                        }
                        rekey_rest_runtime_pre_admission(
                            &state.runtime_pre_admissions,
                            &session_id,
                            &input_id,
                            accepted_input_id.clone(),
                        )
                        .await;
                        if let Some(registration) = pre_admission_registration.take() {
                            registration.disarm();
                        }
                        Ok(())
                    }
                    (
                        meerkat_runtime::AcceptOutcome::Accepted {
                            input_id: accepted_input_id,
                            ..
                        },
                        None,
                    ) => {
                        if let Some(registration) = pre_admission_registration.as_mut() {
                            registration.track_input_id(accepted_input_id.clone());
                        }
                        discard_rest_runtime_pre_admission(
                            &state.runtime_pre_admissions,
                            &session_id,
                            &input_id,
                        )
                        .await;
                        discard_rest_runtime_pre_admission(
                            &state.runtime_pre_admissions,
                            &session_id,
                            accepted_input_id,
                        )
                        .await;
                        if let Some(registration) = pre_admission_registration.take() {
                            registration.disarm();
                        }
                        unregister_rest_runtime_if_new_idle_locked(
                            state,
                            &session_id,
                            runtime_was_registered,
                        )
                        .await
                    }
                    _ => {
                        discard_rest_runtime_pre_admission(
                            &state.runtime_pre_admissions,
                            &session_id,
                            &input_id,
                        )
                        .await;
                        if let Some(registration) = pre_admission_registration.take() {
                            registration.disarm();
                        }
                        unregister_rest_runtime_if_new_idle_locked(
                            state,
                            &session_id,
                            runtime_was_registered,
                        )
                        .await
                    }
                };
                (outcome, handle, cleanup_result)
            }
            Err(err) => {
                discard_rest_runtime_pre_admission(
                    &state.runtime_pre_admissions,
                    &session_id,
                    &input_id,
                )
                .await;
                if let Some(registration) = pre_admission_registration.take() {
                    registration.disarm();
                }
                let error = unregister_rest_runtime_after_api_error_locked(
                    state,
                    &session_id,
                    runtime_was_registered,
                    ApiError::Internal(err.to_string()),
                )
                .await;
                drop(caller_event_tx);
                drain_event_forwarder(&session_id, forward_task).await;
                return RequestTerminal::RespondWithoutPublish(Err(error));
            }
        };

        if let meerkat_runtime::AcceptOutcome::Accepted {
            input_id: accepted_input_id,
            ..
        } = &outcome
            && let Some(ctx) = req_ctx.as_ref()
        {
            let _ = install_exact_rest_input_cancel(
                ctx,
                Arc::clone(&adapter),
                session_id.clone(),
                accepted_input_id.clone(),
            )
            .await;
        }

        if let Err(cleanup) = cleanup_result {
            let primary = missing_runtime_terminal_evidence_error(
                "continue",
                &outcome,
                &session_id,
                &state.realm,
                false,
            );
            let error = ApiError::Internal(runtime_cleanup_failure_message(
                api_error_message(&primary),
                cleanup,
                &session_id,
                "unregister newly prepared REST runtime",
            ));
            drop(caller_event_tx);
            drain_event_forwarder(&session_id, forward_task).await;
            return RequestTerminal::RespondWithoutPublish(Err(error));
        }

        let completion_cleanup_input_id = match (&outcome, &handle) {
            (
                meerkat_runtime::AcceptOutcome::Accepted {
                    input_id: accepted_input_id,
                    ..
                },
                Some(_),
            ) => Some(accepted_input_id.clone()),
            _ => None,
        };
        let handle = match (handle, completion_cleanup_input_id) {
            (Some(handle), Some(accepted_input_id)) => {
                let pre_admissions = state.runtime_pre_admissions.clone();
                let release_session_id = session_id.clone();
                let cleanup_input_id = input_id.clone();
                let cleanup_state = state.clone();
                Some(
                    handle.with_resultful_completion_cleanup(move |completion| async move {
                        let release_pre_admission = match completion {
                            Ok(cleanup_observation) => {
                                cleanup_rest_runtime_after_completion_outcome(
                                    &cleanup_state,
                                    &release_session_id,
                                    cleanup_observation,
                                )
                                .await
                                .map_err(|error| {
                                    rest_completion_cleanup_error(&release_session_id, error)
                                })?
                            }
                            Err(error) => {
                                rest_runtime_wait_failure_releases_pre_admission_result(
                                    &cleanup_state,
                                    &release_session_id,
                                    &error,
                                )
                                .await?
                            }
                        };
                        if release_pre_admission {
                            discard_rest_runtime_pre_admission(
                                &pre_admissions,
                                &release_session_id,
                                &cleanup_input_id,
                            )
                            .await;
                            discard_rest_runtime_pre_admission(
                                &pre_admissions,
                                &release_session_id,
                                &accepted_input_id,
                            )
                            .await;
                        }
                        Ok(())
                    }),
                )
            }
            (handle, _) => handle,
        };
        drop(runtime_registration_guard);
        drop(runtime_registration_lock);

        completion_handle_to_api_result(
            "continue",
            state,
            &outcome,
            handle,
            &session_id,
            &state.realm,
            false,
        )
        .await
    };

    // Drop the sender so the forwarder sees channel closure and can drain.
    drop(caller_event_tx);
    drain_event_forwarder(&session_id, forward_task).await;

    match final_result {
        Ok(run_result) => {
            RequestTerminal::Publish(Ok(Json(run_result_to_response(run_result, &state.realm))))
        }
        Err(err) => {
            // Body-free: a failed run may keep its provisional tail, and a
            // body read would replace the run's error with the tail's
            // revision conflict.
            let archived_now =
                match committed_source_archived(&state.session_service, &session_id).await {
                    Ok(archived) => archived == Some(true),
                    Err(error) => {
                        return RequestTerminal::Publish(Err(ApiError::Internal(format!(
                            "Failed to load session archive state: {error}"
                        ))));
                    }
                };
            if archived_now {
                let cleanup_result =
                    discard_and_cleanup_archived_session_runtime(state, &session_id).await;
                if let Err(cleanup_error) = cleanup_result {
                    return RequestTerminal::Publish(Err(ApiError::Internal(format!(
                        "REST runtime cleanup failed after terminal error: {cleanup_error}"
                    ))));
                }
            }
            // Session exists for continue — this is a Published error.
            RequestTerminal::Publish(Err(err))
        }
    }
}

/// SSE event type used to surface a serialization fault to the stream.
const SSE_SERIALIZATION_ERROR_EVENT: &str = "error";

/// Build the JSON data payload for a serialization-fault SSE error event.
///
/// Built from a [`serde_json::Value`] whose `Display` impl always emits valid
/// JSON, so this is infallible. Carries the typed cause (`message`) rather than
/// laundering it away.
fn sse_serialization_error_data(error: &serde_json::Error) -> String {
    json!({
        "error": "event_serialization_failed",
        "message": error.to_string(),
    })
    .to_string()
}

/// Build an SSE `error` event carrying a typed serialization fault.
///
/// Used when an authoritative SSE payload (a session event or the
/// `session_loaded` snapshot) fails to serialize. The fault must surface to the
/// client as an explicit error rather than be laundered into a fabricated
/// success-shaped event or an empty data frame.
fn sse_serialization_error_event(error: &serde_json::Error) -> Event {
    Event::default()
        .event(SSE_SERIALIZATION_ERROR_EVENT)
        .data(sse_serialization_error_data(error))
}

/// SSE endpoint for streaming session events
async fn session_events(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let session_id = resolve_session_id_for_state(&id, &state)?;

    // load_persisted() only checks the redb store. A session on its first
    // in-progress turn (not yet persisted) will return 404. Future improvement:
    // try read() first for message_count (works for live sessions), fall back
    // to load_persisted() for inactive sessions.
    //
    // A stream opened during a run reports the committed snapshot's message
    // count: the run's provisional tail is not the session's history yet.
    let session = state
        .session_service
        .load_committed_session_tolerating_tail(&session_id)
        .await
        .map_err(|e| ApiError::Internal(format!("{e}")))?
        .ok_or_else(|| ApiError::NotFound(format!("Session not found: {id}")))?;

    let mut rx = state.event_tx.subscribe();

    // Create a stream that sends agent events as SSE events
    let stream = async_stream::stream! {
        // Emit a session_loaded event for compatibility. A serialization fault
        // here is authoritative state we cannot fabricate around: surface it as
        // an SSE `error` event and terminate the stream rather than shipping an
        // empty/fake payload.
        match serde_json::to_string(&json!({
            "session_id": session_id.to_string(),
            "message_count": session.messages().len(),
        })) {
            Ok(data) => yield Ok(Event::default().event("session_loaded").data(data)),
            Err(e) => {
                yield Ok(sse_serialization_error_event(&e));
                return;
            }
        }

        loop {
            match rx.recv().await {
                Ok(payload) => {
                    if payload.session_id != session_id {
                        continue;
                    }

                    let event_type = agent_event_type(&payload.event.payload);
                    // Serializing the authoritative event must not be laundered
                    // into a fabricated success payload: a failure surfaces as
                    // an `error` event carrying the typed cause and ends the
                    // stream.
                    match serde_json::to_string(&payload.event) {
                        Ok(data) => yield Ok(Event::default().event(event_type).data(data)),
                        Err(e) => {
                            yield Ok(sse_serialization_error_event(&e));
                            return;
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    continue;
                }
                Err(broadcast::error::RecvError::Closed) => {
                    break;
                }
            }
        }

        let event = Event::default().event("done").data("{}");
        yield Ok(event);
    };

    Ok(Sse::new(stream))
}

// ---------------------------------------------------------------------------
// Live MCP handlers
// ---------------------------------------------------------------------------

/// Apply staged MCP operations at the turn boundary.
///
/// Mirrors RPC's `apply_mcp_boundary()`: drain queued lifecycle actions,
/// call `apply_staged()`, spawn drain task if removals started, emit events.
/// Returns an error if staged operations fail to apply — the caller should
/// fail the turn to match RPC semantics.
#[cfg(feature = "mcp")]
async fn apply_mcp_boundary(
    state: &AppState,
    session_id: &SessionId,
    event_tx: &mpsc::Sender<EventEnvelope<AgentEvent>>,
    prompt: &mut String,
) -> Result<(), ApiError> {
    let (adapter, turn_number, drain_task_running, lifecycle_tx, mut queued_actions) = {
        let mut map = state.mcp_sessions.write().await;
        let mcp_state = match map.get_mut(session_id) {
            Some(s) => s,
            None => return Ok(()),
        };
        mcp_state.turn_counter = mcp_state.turn_counter.saturating_add(1);
        let mut queued = Vec::new();
        while let Ok(action) = mcp_state.lifecycle_rx.try_recv() {
            queued.push(action);
        }
        (
            mcp_state.adapter.clone(),
            mcp_state.turn_counter,
            mcp_state.drain_task_running.clone(),
            mcp_state.lifecycle_tx.clone(),
            queued,
        )
    };

    // Emit events for queued actions from the background drain task.
    if !queued_actions.is_empty() {
        let drained = std::mem::take(&mut queued_actions);
        let source = meerkat_core::EventSourceIdentity::session(session_id.clone());
        meerkat::surface::emit_mcp_lifecycle_events(
            event_tx,
            &source,
            prompt,
            turn_number,
            drained,
        )
        .await;
    }

    // Apply staged operations — fail the turn on error.
    let result = adapter
        .apply_staged()
        .await
        .map_err(|e| ApiError::Internal(format!("failed to apply staged MCP operations: {e}")))?;

    // Spawn drain task if any removals started.
    if result.delta.lifecycle_actions.iter().any(|action| {
        action.operation == ToolConfigChangeOperation::Remove
            && action.phase == McpLifecyclePhase::Draining
    }) {
        adapter.spawn_removal_drain(drain_task_running, lifecycle_tx);
    }

    queued_actions.extend(result.delta.lifecycle_actions);
    if !queued_actions.is_empty() {
        let source = meerkat_core::EventSourceIdentity::session(session_id.clone());
        meerkat::surface::emit_mcp_lifecycle_events(
            event_tx,
            &source,
            prompt,
            turn_number,
            queued_actions,
        )
        .await;
    }

    Ok(())
}

#[cfg(feature = "mcp")]
async fn apply_mcp_boundary_to_turn_prompt(
    state: &AppState,
    session_id: &SessionId,
    event_tx: &mpsc::Sender<EventEnvelope<AgentEvent>>,
    turn_prompt: &mut ContentInput,
) -> Result<(), ApiError> {
    let mut mcp_text = String::new();
    apply_mcp_boundary(state, session_id, event_tx, &mut mcp_text).await?;
    if !mcp_text.is_empty() {
        let prompt = std::mem::replace(turn_prompt, ContentInput::Text(String::new()));
        let mut blocks = prompt.into_blocks();
        blocks.insert(
            0,
            meerkat_core::types::ContentBlock::Text { text: mcp_text },
        );
        *turn_prompt = ContentInput::Blocks(blocks);
    }
    Ok(())
}

/// The live MCP router of one REST session. Live `mcp/add` servers use the
/// same interactive MCP auth as factory-built sessions: stored credentials,
/// or the typed human-authorization status. Never a browser. They launch
/// inside the host's local MCP launch boundary, as a factory-built router's
/// servers do, and each stdio attempt begins the host's attempt guard first
/// when guards are installed.
#[cfg(feature = "mcp")]
fn session_mcp_router(state: &AppState, session_id: &SessionId) -> McpRouter {
    let router = McpRouter::new_with_stdio_profile(state.mcp_stdio_launch_profile.clone())
        .with_mcp_auth(
            meerkat::McpAuthMode::Interactive,
            meerkat::default_mcp_auth_resolver_in_realm(
                Some(state.provider_auth_persistence.clone()),
                state.runtime_adapter.provider_auth_runtime_authority(),
                state.realm.clone(),
            ),
        );
    // The guards of the factory this state's sessions are built with. A
    // REST router serves a session REST created itself, which is never a
    // mob member, so the owner is the session alone.
    match state.session_service.mcp_attempt_guards() {
        Some(guards) => router.with_attempt_guards(
            guards.clone(),
            meerkat::McpConstructionOwner::new(session_id.clone(), None),
        ),
        None => router,
    }
}

/// Validate session existence and retrieve its MCP adapter.
///
/// Two-step validation:
/// 1. Check session exists in the service (authoritative).
/// 2. Check session has a live MCP adapter (runtime capability).
#[cfg(feature = "mcp")]
async fn resolve_mcp_adapter(
    state: &AppState,
    session_id: &SessionId,
) -> Result<Arc<McpRouterAdapter>, ApiError> {
    // Step 1: session must exist. Presence and archive state are read
    // body-free, so a running session's provisional tail does not refuse it.
    match committed_source_archived(&state.session_service, session_id).await {
        Ok(Some(true)) => {
            cleanup_archived_session_runtime(state, session_id)
                .await
                .map_err(|error| {
                    ApiError::Internal(format!(
                        "failed to clean up archived session runtime: {error}"
                    ))
                })?;
            return Err(ApiError::NotFound(format!(
                "Session not found: {session_id}"
            )));
        }
        Ok(Some(false)) => {}
        Ok(None) => {
            return Err(ApiError::NotFound(format!(
                "Session not found: {session_id}"
            )));
        }
        Err(err) => return Err(ApiError::Internal(format!("Failed to load session: {err}"))),
    }
    // Step 2: session must have a live MCP adapter.
    let map = state.mcp_sessions.read().await;
    map.get(session_id)
        .map(|s| s.adapter.clone())
        .ok_or_else(|| {
            ApiError::Conflict(
                "Live MCP unavailable for this session. Recovery: create a new session \
                 (live MCP adapters are attached at session creation time; sessions from \
                 before the server started do not have them)."
                    .to_string(),
            )
        })
}

/// Validate that path and body session IDs resolve to the same session.
#[cfg(feature = "mcp")]
fn validate_session_id_consistency(
    path_id: &str,
    body_id: &str,
    state: &AppState,
) -> Result<SessionId, ApiError> {
    let path_sid = resolve_session_id_for_state(path_id, state)?;
    let body_sid = resolve_session_id_for_state(body_id, state)?;
    if path_sid != body_sid {
        return Err(ApiError::BadRequest(format!(
            "Session ID mismatch: path={path_id} body={body_id}"
        )));
    }
    Ok(path_sid)
}

/// `POST /sessions/{id}/mcp/add` — stage a live MCP server addition.
#[cfg(feature = "mcp")]
async fn mcp_add(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<meerkat_contracts::McpAddParams>,
) -> Result<Json<meerkat_contracts::McpLiveOpResponse>, ApiError> {
    let session_id = validate_session_id_consistency(&id, &req.session_id, &state)?;
    let server_name = req.server_config.name.clone();
    if server_name.trim().is_empty() {
        return Err(ApiError::BadRequest(
            "server_name cannot be empty".to_string(),
        ));
    }

    let adapter = resolve_mcp_adapter(&state, &session_id).await?;
    let authority = meerkat::surface::mcp_config_mutation_authority(
        state.context_root.clone(),
        state.user_config_root.clone(),
    );
    // REST carries no authenticated attachment control, so a governed
    // runtime refuses here; an ungoverned one keeps the existing add.
    let outcome = meerkat::surface::stage_mcp_live_add(
        &adapter,
        state.runtime_adapter.has_native_work_authorization_host(),
        None,
        &authority,
        req.server_config,
        req.persisted,
    )
    .await
    .map_err(|error| match error {
        meerkat::surface::McpLiveAddError::GovernedRequiresControl
        | meerkat::surface::McpLiveAddError::Refused(_) => ApiError::BadRequestWithData {
            message: error.to_string(),
            code: "mcp_attachment_refused".to_string(),
            details: serde_json::json!({}),
        },
        meerkat::surface::McpLiveAddError::Persist(message)
        | meerkat::surface::McpLiveAddError::Stage(message) => ApiError::Internal(message),
    })?;

    Ok(Json(meerkat::surface::mcp_live_response(
        req.session_id,
        meerkat_contracts::McpLiveOperation::Add,
        Some(server_name),
        outcome.persisted,
    )))
}

/// `POST /sessions/{id}/mcp/remove` — stage a live MCP server removal.
#[cfg(feature = "mcp")]
async fn mcp_remove(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<meerkat_contracts::McpRemoveParams>,
) -> Result<Json<meerkat_contracts::McpLiveOpResponse>, ApiError> {
    let session_id = validate_session_id_consistency(&id, &req.session_id, &state)?;
    if req.server_name.trim().is_empty() {
        return Err(ApiError::BadRequest(
            "server_name cannot be empty".to_string(),
        ));
    }

    let adapter = resolve_mcp_adapter(&state, &session_id).await?;
    let rollback = if req.persisted {
        let authority = meerkat::surface::mcp_config_mutation_authority(
            state.context_root.clone(),
            state.user_config_root.clone(),
        );
        meerkat::surface::persist_mcp_remove_if_requested(true, &authority, &req.server_name)
            .await
            .map_err(ApiError::Internal)?
    } else {
        None
    };

    if let Err(err) = adapter.stage_remove(req.server_name.clone()).await {
        let rollback_message =
            match meerkat::surface::rollback_mcp_persisted_mutation(rollback).await {
                Ok(()) => String::new(),
                Err(rollback_err) => format!("; persisted rollback failed: {rollback_err}"),
            };
        return Err(ApiError::Internal(format!("{err}{rollback_message}")));
    }

    Ok(Json(meerkat::surface::mcp_live_response(
        req.session_id,
        meerkat_contracts::McpLiveOperation::Remove,
        Some(req.server_name),
        rollback.is_some(),
    )))
}

/// `POST /sessions/{id}/mcp/reload` — stage a live MCP server reload.
#[cfg(feature = "mcp")]
async fn mcp_reload(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<meerkat_contracts::McpReloadParams>,
) -> Result<Json<meerkat_contracts::McpLiveOpResponse>, ApiError> {
    let session_id = validate_session_id_consistency(&id, &req.session_id, &state)?;
    if let Some(name) = req.server_name.as_ref()
        && name.trim().is_empty()
    {
        return Err(ApiError::BadRequest(
            "server_name cannot be empty".to_string(),
        ));
    }

    let adapter = resolve_mcp_adapter(&state, &session_id).await?;
    match req.server_name.as_ref() {
        Some(name) => {
            meerkat::surface::validate_reload_target(&adapter, name)
                .await
                .map_err(ApiError::BadRequest)?;
            adapter
                .stage_reload(McpReloadTarget::ServerName(name.clone()))
                .await
                .map_err(ApiError::Internal)?;
        }
        None => {
            // K14: reload-all is the lifecycle owner's typed primitive; a
            // non-clean report surfaces as a typed wire fault, never a
            // half-staged hand loop.
            let report = adapter
                .stage_reload_all()
                .await
                .map_err(|e| ApiError::Internal(e.to_string()))?;
            if !report.is_clean() {
                let failed = report
                    .failed
                    .iter()
                    .map(|failure| format!("{}: {}", failure.server, failure.error))
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(ApiError::Internal(format!(
                    "MCP reload-all staged {} server(s) but rejected: {failed}",
                    report.staged.len()
                )));
            }
        }
    }

    Ok(Json(meerkat::surface::mcp_live_response(
        req.session_id,
        meerkat_contracts::McpLiveOperation::Reload,
        req.server_name,
        false,
    )))
}

/// Clean up MCP state for a session (failure cleanup, archive, shutdown).
#[cfg(feature = "mcp")]
async fn cleanup_mcp_session(state: &AppState, session_id: &SessionId) {
    if let Some(mcp_state) = state.mcp_sessions.write().await.remove(session_id) {
        mcp_state.adapter.shutdown().await;
    }
}

/// Archive cleanup joins the runtime teardown until terminal. The archive
/// already committed; the plain unregister's caller grace answered a saga
/// still completing with `UnregisterInProgress`, which failed the cleanup and
/// skipped the MCP, bridge-mob and comms steps that follow it.
async fn cleanup_archived_session_runtime(
    state: &AppState,
    session_id: &SessionId,
) -> Result<(), SessionError> {
    cleanup_rest_session_runtime_until_terminal(
        state,
        session_id,
        RuntimeCleanupScope::ArchivedSession,
    )
    .await
}

/// The cleanup of a session that stays: the runtime's teardown and the
/// surface steps that follow it, and never the destroy of the mobs the
/// session owns. The entry point for a cleanup that is never an archive.
async fn cleanup_kept_session_runtime(
    state: &AppState,
    session_id: &SessionId,
) -> Result<(), SessionError> {
    cleanup_rest_session_runtime_until_terminal(state, session_id, RuntimeCleanupScope::KeptSession)
        .await
}

/// [`cleanup_archived_session_runtime`] for a completed turn's cleanup: join
/// the exact registration's teardown until terminal instead of the plain
/// unregister's bounded caller wait. The turn really completed, so a saga that
/// outlasts that grace must not surface as a failed cleanup (and withhold the
/// outcome); and once the outcome is delivered the runtime is gone, so a
/// client reusing the session cannot race a half-torn-down registration. The
/// wait ends on the saga's typed terminal result.
///
/// `scope` says what became of the session: the cleanup of a session that
/// stays (a turn whose apply failed) retires its live runtime and destroys
/// none of its mobs.
async fn cleanup_rest_session_runtime_until_terminal(
    state: &AppState,
    session_id: &SessionId,
    scope: RuntimeCleanupScope,
) -> Result<(), SessionError> {
    if let Some(registration) = state
        .runtime_adapter
        .current_session_registration_witness(session_id)
        .await
    {
        match state
            .runtime_adapter
            .unregister_session_registration_until_terminal_if_current(&registration)
            .await
        {
            Ok(_)
            | Err(
                meerkat_runtime::RuntimeDriverError::NotFound { .. }
                | meerkat_runtime::RuntimeDriverError::Destroyed
                | meerkat_runtime::RuntimeDriverError::NotReady { .. },
            ) => {}
            Err(error) => return Err(runtime_driver_error_to_session_error(error)),
        }
    }
    cleanup_rest_runtime_after_unregistered(state, session_id, scope).await
}

/// Retire an archived REST session without erasing either required cleanup
/// phase. Live-session discard runs first so a failure leaves the machine
/// registration intact as the exact retry anchor; only a successful (or
/// already-absent) discard permits the machine-owned unregister saga to run.
async fn discard_and_cleanup_archived_session_runtime(
    state: &AppState,
    session_id: &SessionId,
) -> Result<(), SessionError> {
    match state.session_service.discard_live_session(session_id).await {
        Ok(()) | Err(SessionError::NotFound { .. }) => {}
        Err(error) => return Err(error),
    }
    cleanup_archived_session_runtime(state, session_id).await
}

async fn cleanup_rest_runtime_after_verified_termination(
    state: &AppState,
    session_id: &SessionId,
    cleanup_observation: &meerkat_runtime::CompletionCleanupObservation,
    scope: RuntimeCleanupScope,
) -> Result<(), SessionError> {
    if !cleanup_observation.proves_runtime_termination_for(session_id) {
        return Err(SessionError::Unsupported(format!(
            "REST runtime termination cleanup for {session_id} lacks machine-owned termination proof"
        )));
    }
    if state.runtime_adapter.contains_session(session_id).await {
        return Err(SessionError::Unsupported(format!(
            "REST runtime termination cleanup for {session_id} expected an already-absent registration"
        )));
    }
    cleanup_rest_runtime_after_unregistered(state, session_id, scope).await
}

/// The surface steps that follow the runtime's unregister. The mobs the
/// session owns are destroyed for an archived session only
/// ([`RuntimeCleanupScope::ArchivedSession`]); the MCP and comms steps run
/// for a session that stays too, and its next turn builds them again.
async fn cleanup_rest_runtime_after_unregistered(
    state: &AppState,
    session_id: &SessionId,
    scope: RuntimeCleanupScope,
) -> Result<(), SessionError> {
    #[cfg(feature = "mob")]
    if scope == RuntimeCleanupScope::ArchivedSession {
        state
            .mob_state
            .destroy_bridge_session_mobs(&session_id.to_string())
            .await
            .map_err(|error| {
                error.into_session_error(
                    "failed to destroy bridge session mobs during REST runtime cleanup",
                )
            })?;
    }
    #[cfg(not(feature = "mob"))]
    let _ = scope;
    #[cfg(feature = "mcp")]
    cleanup_mcp_session(state, session_id).await;
    #[cfg(feature = "comms")]
    abort_comms_drain_for_archived_session(state, session_id).await?;
    Ok(())
}

async fn cleanup_archived_session_surface_runtime(
    state: &AppState,
    session_id: &SessionId,
) -> Result<(), SessionError> {
    // Joined until terminal for the same reason as
    // `cleanup_archived_session_runtime`.
    match state
        .runtime_adapter
        .unregister_current_session_registration_until_terminal(session_id)
        .await
    {
        Ok(_)
        | Err(
            meerkat_runtime::RuntimeDriverError::NotFound { .. }
            | meerkat_runtime::RuntimeDriverError::Destroyed
            | meerkat_runtime::RuntimeDriverError::NotReady { .. },
        ) => {}
        Err(error) => return Err(runtime_driver_error_to_session_error(error)),
    }
    #[cfg(feature = "mcp")]
    cleanup_mcp_session(state, session_id).await;
    #[cfg(feature = "comms")]
    abort_comms_drain_for_archived_session(state, session_id).await?;
    Ok(())
}

/// Abort a session's comms drain during archive cleanup.
///
/// The session's runtime may already be absent or terminal by the time this
/// cleanup runs (the archive destroyed it, or the session never had a REST
/// surface runtime). The machine legitimately rejects drain commands for such
/// runtimes; those verdicts prove no drain remains running, which is exactly
/// the post-condition this cleanup wants. Any other fault is propagated.
#[cfg(feature = "comms")]
async fn abort_comms_drain_for_archived_session(
    state: &AppState,
    session_id: &SessionId,
) -> Result<(), SessionError> {
    match state.runtime_adapter.abort_comms_drain(session_id).await {
        Ok(()) => Ok(()),
        Err(
            meerkat_runtime::RuntimeDriverError::NotFound { .. }
            | meerkat_runtime::RuntimeDriverError::Destroyed
            | meerkat_runtime::RuntimeDriverError::NotReady { .. },
        ) => Ok(()),
        Err(error) => Err(SessionError::Agent(
            meerkat_core::error::AgentError::InternalError(error.to_string()),
        )),
    }
}

async fn archive_session_with_runtime_cleanup(
    state: AppState,
    session_id: SessionId,
) -> Result<(), SessionError> {
    let service = Arc::clone(&state.session_service);
    let result_session_id = session_id.clone();
    let (result_tx, result_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        #[cfg(feature = "mob")]
        match state
            .mob_state
            .archive_mob_owned_bridge_session_with_cleanup(
                &session_id,
                "failed to destroy bridge session mobs during REST mob-owned archive cleanup",
            )
            .await
        {
            Ok(true) => {
                let _ = result_tx
                    .send(cleanup_archived_session_surface_runtime(&state, &session_id).await);
                return;
            }
            Ok(false) => {}
            Err(error) => {
                let _ = result_tx.send(Err(error));
                return;
            }
        }

        #[cfg(feature = "mob")]
        let had_cleanup_anchor = state
            .mob_state
            .has_bridge_session_scoped_mobs(&session_id.to_string())
            .await;
        #[cfg(not(feature = "mob"))]
        let had_cleanup_anchor = false;

        let mut result = service
            .archive_with_machine_protocol(
                &session_id,
                MachineSessionArchiveProtocol::from_machine(state.runtime_adapter.as_ref()),
            )
            .await;
        let not_found = matches!(&result, Err(SessionError::NotFound { .. }));
        if (result.is_ok() || not_found)
            && let Err(error) = cleanup_archived_session_runtime(&state, &session_id).await
        {
            let _ = result_tx.send(Err(error));
            return;
        }
        if not_found && had_cleanup_anchor {
            // The durable session archive landed on an earlier attempt, but
            // that caller failed while destroying session-owned mobs. This
            // exact retry owns the retained cleanup work it just completed,
            // so report convergence instead of laundering success into a
            // stale public NotFound response.
            result = Ok(());
        }
        let _ = result_tx.send(result);
    });
    result_rx.await.map_err(|_| {
        SessionError::Agent(meerkat_core::error::AgentError::InternalError(format!(
            "REST archive task ended before reporting a result for {result_session_id}"
        )))
    })?
}

/// Shut down all MCP adapters (called on server shutdown).
#[cfg(feature = "mcp")]
pub async fn shutdown_all_mcp_sessions(state: &AppState) {
    let sessions: Vec<_> = state.mcp_sessions.write().await.drain().collect();
    for (_, mcp_state) in sessions {
        mcp_state.adapter.shutdown().await;
    }
}

/// Unregister every current runtime registration at the server's graceful
/// shutdown (SIGTERM or Ctrl+C), each until its teardown is terminal, with the
/// runtime's graceful shutdown disposition
/// ([`meerkat_runtime::MeerkatMachine::graceful_shutdown_queued_inputs`]): a
/// runtime with a persistence store requeues, so a session's eligible queued
/// prompts stay queued for its next start and the runtime's stop keeps the
/// run in flight of a session that commits each round; a runtime without one
/// stops them. The server calls it when the shutdown signal arrives, before
/// its HTTP drain, so an open request waiting on such a run is answered
/// instead of holding the drain open, and once more after the drain for a
/// session registered meanwhile. It cancels the requests still tracked only
/// after that, as cancelling them first would cancel such a run. A teardown
/// that fails is logged, and the rest still run.
///
/// Each session is unregistered under its REST runtime registration lock,
/// which a request holds from its first read of the session's registration
/// until its input is admitted. A request that holds it when the signal
/// arrives is therefore admitted into the registration this call then ends:
/// its prompt stays queued for the next start and its caller is told so. A
/// request that takes the lock afterwards reads the session as this call
/// left it.
pub async fn unregister_runtime_sessions_for_shutdown(state: &AppState) {
    let queued_inputs = state.runtime_adapter.graceful_shutdown_queued_inputs();
    for listed in state
        .runtime_adapter
        .current_session_registration_witnesses()
        .await
    {
        let session_id = listed.session_id();
        let runtime_registration_lock = rest_runtime_registration_lock(state, session_id);
        let _runtime_registration_guard = runtime_registration_lock.mutex().lock().await;
        // Read again under the lock: the registration a request that held
        // the lock left, not the one listed before the wait.
        let Some(registration) = state
            .runtime_adapter
            .current_session_registration_witness(session_id)
            .await
        else {
            continue;
        };
        if let Err(error) = state
            .runtime_adapter
            .unregister_session_registration_until_terminal_with_queued_inputs_if_current(
                &registration,
                queued_inputs,
            )
            .await
        {
            tracing::warn!(
                session_id = %registration.session_id(),
                %error,
                "runtime registration teardown failed during REST shutdown"
            );
        }
    }
}

/// API error types
#[derive(Debug)]
pub enum ApiError {
    OperationAuthorization(meerkat_core::OperationAuthorizationError),
    /// A current, permitted operation settled its required review locally.
    OperationReview(meerkat_core::OperationReviewRefusal),
    BadRequest(String),
    BadRequestWithData {
        message: String,
        code: String,
        details: Value,
    },
    Unauthorized(String),
    NotFound(String),
    Conflict(String),
    DuplicateInput {
        existing_id: String,
    },
    Configuration(String),
    Agent(String),
    Internal(String),
    InternalWithData {
        message: String,
        code: String,
        details: Value,
    },
    RequestCancelled {
        details: Option<Value>,
    },
    DuplicateRequestId {
        request_id: String,
    },
    ServiceUnavailable(String),
    /// The input completed, but its result may not be disclosed to this
    /// reader: its scoped destination is not current. Not a failure of the
    /// input.
    ResultDisclosureRefused(String),
    SessionRuntimeUnavailable {
        message: String,
        details: Value,
    },
    Gone(String),
    /// Retryable `SESSION_BUSY` (409) with typed details, e.g. a runtime
    /// teardown still completing past the caller's bounded wait.
    SessionBusyWithData {
        message: String,
        details: Value,
    },
    /// `SESSION_NOT_RUNNING` (409) with typed details, e.g. a wait a graceful
    /// stop ended by keeping its input queued for the session's next start.
    /// Not a retryable unavailability: resubmitting would run the input
    /// twice.
    SessionNotRunningWithData {
        message: String,
        details: Value,
    },
    /// `ADMISSION_IN_PROGRESS` (409): a realm admission fence the write
    /// needs is held beyond its bound. Nothing started or was written; it
    /// may be retried once the hold ends, which can be only when the process
    /// holding it restarts.
    AdmissionInProgress(String),
    /// `ADMISSION_FENCE_UNAVAILABLE` (503): a realm admission fence the
    /// write needs could not be used. Nothing started or was written.
    AdmissionFenceUnavailable(String),
}

/// `ApiError::SessionBusyWithData` for a typed retryable runtime teardown
/// still in progress (`SessionError::runtime_teardown_in_progress`).
fn session_runtime_unavailable_api_error(error: &SessionError) -> Option<ApiError> {
    match error.primary_error() {
        // A session whose hosting claim is unavailable (#1813) travels the
        // same 503 class, with `kind = "session_hosting_unavailable"`.
        SessionError::RuntimeUnavailable { .. } | SessionError::HostingUnavailable { .. } => {
            Some(ApiError::SessionRuntimeUnavailable {
                message: error.to_string(),
                details: meerkat_contracts::error::session_error_details(error)?,
            })
        }
        _ => None,
    }
}

/// `ApiError::SessionNotRunningWithData` for a session withheld from resume
/// by a durable hold: the canonical `409` `SESSION_NOT_RUNNING`, with the
/// hold's typed `durable_resume_hold` payload, whose `session_error_code`
/// names the hold, as JSON-RPC and MCP answer it. The content is retained;
/// the hold clears once it is reconciled. `None` for any other error.
fn session_durable_hold_api_error(error: &SessionError) -> Option<ApiError> {
    error.durable_resume_hold()?;
    Some(ApiError::SessionNotRunningWithData {
        message: error.to_string(),
        details: meerkat_contracts::error::session_error_details(error).unwrap_or(Value::Null),
    })
}

/// `ApiError::BadRequestWithData` for a refused `reasoning_effort` level
/// (`AgentError::ReasoningEffortRefused`): HTTP 400 with the session
/// transport's code (`INVALID_PARAMS`) and the error's typed data as
/// details, `{"kind": "reasoning_effort_refused", "retryable": <bool>,
/// "reasoning_effort_refusal": {...}}`, as JSON-RPC answers it. `None` for
/// any other error.
fn reasoning_effort_refused_api_error(error: &SessionError) -> Option<ApiError> {
    let SessionError::Agent(agent_error) = error.primary_error() else {
        return None;
    };
    if !matches!(
        agent_error.primary_error(),
        meerkat_core::error::AgentError::ReasoningEffortRefused(_)
    ) {
        return None;
    }
    Some(ApiError::BadRequestWithData {
        message: error.to_string(),
        code: meerkat_contracts::error::session_transport_error_code(error).to_string(),
        details: error.structured_data()?,
    })
}

/// `ApiError::BadRequestWithData` for a session build refused because the
/// account behind its route does not serve the model the caller named
/// (`SessionError::account_model_refused`): HTTP 400 with the session
/// transport's code (`INVALID_PARAMS`) and the error's typed data as
/// details, `{"kind": "account_model_refused", "retryable": false,
/// "account_model_refusal": {...}, "agent_build_failure_cause":
/// "LlmIdentityUnresolvable"}`, as `rkat run` prints it. A client reads the
/// refusal from the details and never from the text. `None` for any other
/// error.
fn account_model_refused_api_error(error: &SessionError) -> Option<ApiError> {
    if !error.is_account_model_refused() {
        return None;
    }
    Some(ApiError::BadRequestWithData {
        message: error.to_string(),
        code: meerkat_contracts::error::session_transport_error_code(error).to_string(),
        details: meerkat_contracts::error::session_error_details(error)?,
    })
}

/// `ApiError::InternalWithData` for a build, or the client build of a
/// reconfiguration, that provider authentication prevented (a sign-in that
/// requires a new sign-in, for one): HTTP 500 under `code`, with `message`,
/// and the error's typed data as details, `{"cause": "provider_auth",
/// "kind": <auth kind>, "provider": ...}` with `realm_id` and `binding_id`
/// when the session names a binding, as JSON-RPC answers it. The status,
/// the code and the message are the caller's, the ones its path answered
/// this failure with as text only; a client reads what to do from the
/// details and never from the text. `None` for any other error.
fn provider_auth_api_error(error: &SessionError, code: &str, message: String) -> Option<ApiError> {
    error.provider_auth_failure_data()?;
    Some(ApiError::InternalWithData {
        message,
        code: code.to_string(),
        details: meerkat_contracts::error::session_error_details(error)?,
    })
}

/// The answer of a turn that failed for a refused `reasoning_effort` level
/// (its typed reason is the refusal): exactly the answer of a refused build
/// ([`reasoning_effort_refused_api_error`]), so a caller sees one shape
/// whichever checkpoint refused. When the turn belongs to the request that
/// created its session, the details also name the created session
/// (`session_id`, `session_ref`, `session_created`, `resumable`), as a
/// created session's other turn failures do, so the caller does not lose it.
/// `None` for any other turn error.
fn reasoning_effort_refused_turn_api_error(
    turn_error: &meerkat_core::TurnErrorMetadata,
    session_id: &SessionId,
    realm: &meerkat_core::RealmId,
    session_created: bool,
) -> Option<ApiError> {
    let Some(meerkat_core::event::AgentErrorReason::ReasoningEffortRefused { refusal }) =
        &turn_error.reason
    else {
        return None;
    };
    let answer = reasoning_effort_refused_api_error(&SessionError::Agent(
        meerkat_core::error::AgentError::ReasoningEffortRefused(refusal.clone()),
    ))?;
    if !session_created {
        return Some(answer);
    }
    Some(match answer {
        ApiError::BadRequestWithData {
            message,
            code,
            details: Value::Object(mut details),
        } => {
            details.insert("session_id".to_string(), json!(session_id.to_string()));
            details.insert(
                "session_ref".to_string(),
                json!(format_session_ref(realm, session_id)),
            );
            details.insert("session_created".to_string(), json!(true));
            details.insert("resumable".to_string(), json!(true));
            ApiError::BadRequestWithData {
                message,
                code,
                details: Value::Object(details),
            }
        }
        other => other,
    })
}

fn session_busy_api_error(error: &SessionError) -> Option<ApiError> {
    match error.primary_error() {
        SessionError::FailedWithData { message, data }
            if error.is_runtime_teardown_in_progress() =>
        {
            Some(ApiError::SessionBusyWithData {
                message: message.clone(),
                details: error.structured_data().unwrap_or_else(|| data.clone()),
            })
        }
        // Another runtime owner hosts the session (#1813): the busy class
        // with `kind = "session_served_elsewhere"`.
        SessionError::ServedElsewhere { .. } => Some(ApiError::SessionBusyWithData {
            message: error.to_string(),
            details: error.structured_data().unwrap_or(Value::Null),
        }),
        _ => None,
    }
}

fn api_error_message(error: &ApiError) -> String {
    match error {
        ApiError::OperationAuthorization(error) => error.to_string(),
        ApiError::OperationReview(refusal) => refusal.to_string(),
        ApiError::BadRequest(message)
        | ApiError::Unauthorized(message)
        | ApiError::NotFound(message)
        | ApiError::Conflict(message)
        | ApiError::Configuration(message)
        | ApiError::Agent(message)
        | ApiError::Internal(message)
        | ApiError::ServiceUnavailable(message)
        | ApiError::Gone(message)
        | ApiError::ResultDisclosureRefused(message)
        | ApiError::AdmissionInProgress(message)
        | ApiError::AdmissionFenceUnavailable(message) => message.clone(),
        ApiError::BadRequestWithData { message, .. }
        | ApiError::InternalWithData { message, .. }
        | ApiError::SessionBusyWithData { message, .. }
        | ApiError::SessionNotRunningWithData { message, .. }
        | ApiError::SessionRuntimeUnavailable { message, .. } => message.clone(),
        ApiError::DuplicateInput { existing_id } => {
            format!("duplicate input: {existing_id}")
        }
        ApiError::RequestCancelled { .. } => "request cancelled".to_string(),
        ApiError::DuplicateRequestId { request_id } => {
            format!("duplicate request id: {request_id}")
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message, details) = match self {
            ApiError::OperationAuthorization(error) => {
                let (status, code) = match error {
                    meerkat_core::OperationAuthorizationError::Refused(_) => {
                        (StatusCode::FORBIDDEN, "OPERATION_REFUSED")
                    }
                    meerkat_core::OperationAuthorizationError::Unavailable => (
                        StatusCode::SERVICE_UNAVAILABLE,
                        "OPERATION_AUTHORIZATION_UNAVAILABLE",
                    ),
                    meerkat_core::OperationAuthorizationError::ObservationUnavailable(_) => (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "OPERATION_OBSERVATION_UNAVAILABLE",
                    ),
                };
                (status, code.to_string(), error.to_string(), None)
            }
            ApiError::OperationReview(refusal) => {
                let (status, details) = match refusal {
                    meerkat_core::OperationReviewRefusal::Unsatisfied { kind } => {
                        (StatusCode::FORBIDDEN, json!({ "kind": kind }))
                    }
                    meerkat_core::OperationReviewRefusal::Unavailable { kind } => {
                        (StatusCode::SERVICE_UNAVAILABLE, json!({ "kind": kind }))
                    }
                };
                (
                    status,
                    refusal.code().to_string(),
                    refusal.to_string(),
                    Some(details),
                )
            }

            ApiError::BadRequest(msg) => (
                StatusCode::BAD_REQUEST,
                "BAD_REQUEST".to_string(),
                msg,
                None,
            ),
            ApiError::BadRequestWithData {
                message,
                code,
                details,
            } => (StatusCode::BAD_REQUEST, code, message, Some(details)),
            ApiError::Unauthorized(msg) => (
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED".to_string(),
                msg,
                None,
            ),
            ApiError::NotFound(msg) => (StatusCode::NOT_FOUND, "NOT_FOUND".to_string(), msg, None),
            ApiError::Conflict(msg) => (StatusCode::CONFLICT, "CONFLICT".to_string(), msg, None),
            ApiError::DuplicateInput { existing_id } => {
                let body = Json(serde_json::json!({
                    "error": "duplicate_input",
                    "code": "DUPLICATE_INPUT",
                    "existing_id": existing_id,
                }));
                return (StatusCode::CONFLICT, body).into_response();
            }
            ApiError::Configuration(msg) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "CONFIGURATION_ERROR".to_string(),
                msg,
                None,
            ),
            ApiError::Agent(msg) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "AGENT_ERROR".to_string(),
                msg,
                None,
            ),
            ApiError::Internal(msg) => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "INTERNAL_ERROR".to_string(),
                msg,
                None,
            ),
            ApiError::InternalWithData {
                message,
                code,
                details,
            } => (
                StatusCode::INTERNAL_SERVER_ERROR,
                code,
                message,
                Some(details),
            ),
            ApiError::RequestCancelled { details } => (
                StatusCode::from_u16(499).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR),
                "REQUEST_CANCELLED".to_string(),
                "request cancelled".to_string(),
                details,
            ),
            ApiError::DuplicateRequestId { request_id } => (
                StatusCode::CONFLICT,
                "DUPLICATE_REQUEST_ID".to_string(),
                format!("request ID already in flight: {request_id}"),
                None,
            ),
            ApiError::ServiceUnavailable(msg) => (
                StatusCode::SERVICE_UNAVAILABLE,
                "SERVICE_UNAVAILABLE".to_string(),
                msg,
                None,
            ),
            ApiError::SessionRuntimeUnavailable { message, details } => (
                StatusCode::SERVICE_UNAVAILABLE,
                "SESSION_RUNTIME_UNAVAILABLE".to_string(),
                message,
                Some(details),
            ),
            ApiError::Gone(msg) => (StatusCode::GONE, "GONE".to_string(), msg, None),
            ApiError::ResultDisclosureRefused(msg) => (
                StatusCode::FORBIDDEN,
                "RESULT_DISCLOSURE_REFUSED".to_string(),
                msg,
                None,
            ),
            ApiError::SessionBusyWithData { message, details } => (
                StatusCode::CONFLICT,
                "SESSION_BUSY".to_string(),
                message,
                Some(details),
            ),
            ApiError::SessionNotRunningWithData { message, details } => (
                StatusCode::CONFLICT,
                "SESSION_NOT_RUNNING".to_string(),
                message,
                Some(details),
            ),
            ApiError::AdmissionInProgress(message) => (
                admission_status(meerkat_contracts::ErrorCode::AdmissionInProgress),
                meerkat_contracts::ErrorCode::AdmissionInProgress.to_string(),
                message,
                None,
            ),
            ApiError::AdmissionFenceUnavailable(message) => (
                admission_status(meerkat_contracts::ErrorCode::AdmissionFenceUnavailable),
                meerkat_contracts::ErrorCode::AdmissionFenceUnavailable.to_string(),
                message,
                None,
            ),
        };

        let body = Json(ErrorResponse {
            error: message,
            code,
            details,
        });

        (status, body).into_response()
    }
}

/// The HTTP status of an admission fence refusal, from its public code.
fn admission_status(code: meerkat_contracts::ErrorCode) -> StatusCode {
    StatusCode::from_u16(code.http_status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use chrono::{Duration, Utc};

    mod allowed_origins_tests;
    pub(crate) mod committed_reads_tests;
    mod config_patch_body_tests;
    mod config_set_body_tests;
    mod copilot_sign_in_at_the_door_tests;
    mod default_context_root_tests;
    mod served_hosts_tests;
    use futures::stream;
    use meerkat::{OccurrenceFailureClass, OccurrencePhase, ScheduleId};
    use meerkat_client::{LlmDoneOutcome, LlmError, LlmEvent, LlmRequest};
    use meerkat_core::{
        MemoryConfigStore, SelfHostedApiStyle, SelfHostedServerConfig, SelfHostedTransport,
        SessionId,
    };
    use serde_json::json;
    use std::path::PathBuf;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering};
    use tempfile::TempDir;

    /// A WorkGraph write whose attention mark could not be made is answered
    /// with the service's own text and nothing of this door's: an internal
    /// error whose message is the error's sentence.
    #[test]
    fn a_workgraph_mark_that_could_not_be_made_is_answered_with_the_services_text_alone() {
        let service_answer = meerkat::WorkGraphError::AttentionMarkNotMade {
            binding_id: None,
            detail: "one fixed sentence".to_string(),
        };
        let service_text = service_answer.to_string();
        assert!(
            matches!(
                workgraph_error_to_api(service_answer),
                ApiError::Internal(message) if message == service_text
            ),
            "the door's answer is the service's text"
        );
    }

    /// Every durable resume hold of session `id`, with its own session error
    /// code and its `durable_resume_hold` token.
    fn durable_resume_hold_errors(
        id: &SessionId,
    ) -> [(SessionError, &'static str, &'static str); 4] {
        [
            (
                SessionError::DurableTailHeldForRecovery { id: id.clone() },
                "SESSION_DURABLE_TAIL_HELD_FOR_RECOVERY",
                "tail_held_for_recovery",
            ),
            (
                SessionError::DurableTailRecoveryRefused { id: id.clone() },
                "SESSION_DURABLE_TAIL_RECOVERY_REFUSED",
                "recovery_refused",
            ),
            (
                SessionError::DurableEvidenceQuarantined { id: id.clone() },
                "SESSION_DURABLE_EVIDENCE_QUARANTINED",
                "evidence_quarantined",
            ),
            (
                SessionError::WholeBlobAuditedEndpointDivergence { id: id.clone() },
                "SESSION_WHOLEBLOB_AUDITED_ENDPOINT_DIVERGENCE",
                "audited_endpoint_divergence",
            ),
        ]
    }

    /// REST's answer for a session withheld from resume by a durable hold:
    /// the canonical `409` `SESSION_NOT_RUNNING`, whose details carry the
    /// hold, its own session error code (`code`), the session and the
    /// retained content.
    async fn assert_durable_hold_answer(error: ApiError, id: &SessionId, code: &str, hold: &str) {
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT, "{code}");
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read the error body");
        let body: Value = serde_json::from_slice(&bytes).expect("a JSON error body");
        assert_eq!(body["code"], "SESSION_NOT_RUNNING", "{code}");
        assert_eq!(body["details"]["session_error_code"], code);
        assert_eq!(body["details"]["durable_resume_hold"], hold);
        assert_eq!(body["details"]["content_retained"], true);
        assert_eq!(body["details"]["session_id"], id.to_string());
    }

    /// A start or attach of a session withheld from resume by a durable hold
    /// keeps the hold through the attach path's runtime error and answers
    /// `409` `SESSION_NOT_RUNNING` with the hold's typed payload (the content
    /// is retained), not a `500`.
    #[tokio::test]
    async fn a_withheld_durable_tail_refuses_the_rest_attach_typed() {
        let id = SessionId::new();
        for (error, code, hold) in durable_resume_hold_errors(&id) {
            let driver = runtime_driver_error_from_session_error(error);
            assert!(
                matches!(
                    &driver,
                    meerkat_runtime::RuntimeDriverError::DurableResumeHeld { session_id, .. }
                        if session_id == &id
                ),
                "{code}: the hold survives the attach path: {driver:?}"
            );
            assert_eq!(
                runtime_driver_error_to_session_error(driver.clone()).code(),
                code
            );
            assert_durable_hold_answer(
                runtime_executor_attach_error_to_api(driver),
                &id,
                code,
                hold,
            )
            .await;
        }
    }

    /// A create refused with a durable hold answers `409`
    /// `SESSION_NOT_RUNNING` with the hold's typed payload, not an
    /// `AGENT_ERROR` `500`.
    #[tokio::test]
    async fn a_durable_hold_refuses_the_rest_create_as_not_running() {
        let id = SessionId::new();
        for (error, code, hold) in durable_resume_hold_errors(&id) {
            assert_durable_hold_answer(create_session_error_to_api(error), &id, code, hold).await;
        }
    }

    /// An archive refused with a durable hold (the archive's own tail settle
    /// holding or refusing the tail, or a WholeBlob document that needs the
    /// audited-endpoint repair) answers `409` `SESSION_NOT_RUNNING` with the
    /// hold's typed payload, not an internal `500`.
    #[tokio::test]
    async fn a_durable_hold_refuses_the_rest_archive_as_not_running() {
        let id = SessionId::new();
        for (error, code, hold) in durable_resume_hold_errors(&id) {
            assert_durable_hold_answer(
                archive_session_error_to_api_error(&id.to_string(), error),
                &id,
                code,
                hold,
            )
            .await;
        }
    }

    /// A wait a graceful stop ended by keeping the input queued for the next
    /// start answers what the generated wait-failure authority resolves, the
    /// same before and after its session is gone: the pre-admission is
    /// released, and the answer is `409` `SESSION_NOT_RUNNING` (not a
    /// retryable `503`) with `details.kind` `requeued_across_stop`, the input,
    /// the stop time and `resumable`. A closed waiter keeps its internal class.
    #[tokio::test]
    async fn a_wait_requeued_across_a_stop_answers_its_generated_class() {
        let adapter = meerkat_runtime::MeerkatMachine::ephemeral();
        let session_id = SessionId::new();
        let input_id = meerkat_core::lifecycle::InputId::new();
        let realm = meerkat_core::RealmId::parse("requeue-realm").expect("realm");
        let stopped_at = Utc::now();
        let requeued =
            meerkat_runtime::completion::CompletionWaitError::RequeuedAcrossStop { stopped_at };
        for registered in [false, true] {
            if registered {
                adapter
                    .prepare_bindings(session_id.clone())
                    .await
                    .expect("session should prepare runtime bindings");
            }
            let authority = adapter
                .resolve_runtime_completion_wait_failure(&session_id, &requeued)
                .await
                .unwrap_or_else(|error| {
                    panic!("registered={registered}: a kept input's wait must resolve: {error:?}")
                });
            assert!(
                authority.releases_pre_admission(),
                "registered={registered}"
            );
            let response = runtime_completion_wait_failure_api_error(
                &requeued,
                authority,
                &session_id,
                Some(&input_id),
                &realm,
                false,
            )
            .into_response();
            assert_eq!(
                response.status(),
                StatusCode::CONFLICT,
                "registered={registered}"
            );
            let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                body["code"], "SESSION_NOT_RUNNING",
                "registered={registered}"
            );
            assert_eq!(
                body["details"],
                json!({
                    "kind": "requeued_across_stop",
                    "reason": "requeued_across_stop",
                    "session_id": session_id.to_string(),
                    "session_ref": format_session_ref(&realm, &session_id),
                    "session_created": false,
                    "input_id": input_id.to_string(),
                    "stopped_at": stopped_at,
                    "resumable": true,
                }),
                "registered={registered}"
            );
        }

        let closed = meerkat_runtime::completion::CompletionWaitError::ChannelClosed;
        let authority = adapter
            .resolve_runtime_completion_wait_failure(&session_id, &closed)
            .await
            .expect("a registered session resolves a closed waiter");
        match runtime_completion_wait_failure_api_error(
            &closed,
            authority,
            &session_id,
            None,
            &realm,
            false,
        ) {
            ApiError::InternalWithData { code, .. } => {
                assert_eq!(code, "RUNTIME_COMPLETION_CHANNEL_CLOSED");
            }
            other => panic!("a closed waiter keeps its internal class, got {other:?}"),
        }
    }

    struct FailDeleteOpsLifecycleOnceStore {
        inner: Arc<meerkat_runtime::InMemoryRuntimeStore>,
        fail_delete: AtomicBool,
    }

    // This is a fault-injection decorator, not a reduced-capability store.
    // Keep the inner store's typed session, input, and lifecycle authority
    // surfaces intact; RuntimeStore's Unsupported defaults are fail-closed
    // capability declarations and are not transparent forwarding behavior.
    #[async_trait]
    impl meerkat_runtime::RuntimeStore for FailDeleteOpsLifecycleOnceStore {
        fn session_authority_ops(&self) -> &dyn meerkat_runtime::store::RuntimeSessionAuthorityOps {
            self.inner.session_authority_ops()
        }

        fn session_persistence_profile(
            &self,
        ) -> meerkat_runtime::store::RuntimeSessionPersistenceProfile {
            meerkat_runtime::RuntimeStore::session_persistence_profile(self.inner.as_ref())
        }

        fn session_boundary_authority_read_cost(
            &self,
        ) -> meerkat_runtime::store::RuntimeSessionAuthorityReadCost {
            self.inner.session_boundary_authority_read_cost()
        }

        async fn commit_prepared_session_boundary(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            request: meerkat_runtime::store::PreparedRuntimeSessionCommit,
        ) -> Result<
            meerkat_runtime::store::PreparedRuntimeSessionCommitResult,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .commit_prepared_session_boundary(runtime_id, request)
                .await
        }

        async fn load_session_boundary_authority(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            Option<meerkat_runtime::store::RuntimeSessionAuthority>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner.load_session_boundary_authority(runtime_id).await
        }

        async fn load_whole_blob_store_authority(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            Option<meerkat_runtime::store::WholeBlobStoreAuthority>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner.load_whole_blob_store_authority(runtime_id).await
        }

        async fn load_committed_whole_blob_snapshot(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            Option<meerkat_runtime::store::CommittedWholeBlobSnapshot>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_committed_whole_blob_snapshot(runtime_id)
                .await
        }

        async fn commit_prepared_whole_blob_snapshot_cas(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            prepared: meerkat_runtime::store::PreparedWholeBlobSnapshotCas,
        ) -> Result<
            meerkat_runtime::store::WholeBlobSnapshotCasOutcome,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .commit_prepared_whole_blob_snapshot_cas(runtime_id, prepared)
                .await
        }

        async fn delete_runtime_session_catalog_entry(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            self.inner
                .delete_runtime_session_catalog_entry(runtime_id)
                .await
        }

        async fn load_runtime_session_catalog_entry(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            Option<meerkat_runtime::store::RuntimeSessionCatalogEntry>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_runtime_session_catalog_entry(runtime_id)
                .await
        }

        async fn list_runtime_session_catalog_entries(
            &self,
            filter: meerkat_core::SessionFilter,
        ) -> Result<
            Vec<meerkat_runtime::store::RuntimeSessionCatalogEntry>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .list_runtime_session_catalog_entries(filter)
                .await
        }

        async fn write_prepared_whole_blob_provisional_tail(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            prepared: meerkat_runtime::store::PreparedWholeBlobProvisionalTail,
        ) -> Result<
            meerkat_runtime::store::WholeBlobProvisionalTailAuthority,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .write_prepared_whole_blob_provisional_tail(runtime_id, prepared)
                .await
        }

        async fn load_whole_blob_provisional_tail(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            Option<meerkat_runtime::store::CommittedWholeBlobProvisionalTail>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_whole_blob_provisional_tail(runtime_id)
                .await
        }

        async fn discard_whole_blob_provisional_tail(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected: &meerkat_runtime::store::WholeBlobProvisionalTailAuthority,
        ) -> Result<bool, meerkat_runtime::RuntimeStoreError> {
            self.inner
                .discard_whole_blob_provisional_tail(runtime_id, expected)
                .await
        }

        fn supports_compaction_projection_outbox(&self) -> bool {
            meerkat_runtime::RuntimeStore::supports_compaction_projection_outbox(
                self.inner.as_ref(),
            )
        }

        fn input_state_batch_cas_implementation_profile(
            &self,
        ) -> meerkat_runtime::store::InputStateBatchCasImplementationProfile {
            self.inner.input_state_batch_cas_implementation_profile()
        }

        async fn observe_machine_lifecycle(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            meerkat_runtime::store::MachineLifecycleObservation,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner.observe_machine_lifecycle(runtime_id).await
        }

        async fn compare_and_swap_machine_lifecycle(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected: meerkat_runtime::store::MachineLifecycleExpectedVersion,
            replacement: meerkat_runtime::store::MachineLifecycleCommit,
        ) -> Result<
            meerkat_runtime::store::MachineLifecycleCasOutcome,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .compare_and_swap_machine_lifecycle(runtime_id, expected, replacement)
                .await
        }

        async fn compare_and_swap_machine_lifecycle_with_fence(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected: meerkat_runtime::store::MachineLifecycleExpectedVersion,
            replacement: meerkat_runtime::store::MachineLifecycleCommit,
            write_fence: Arc<dyn meerkat_runtime::store::RuntimeStoreWriteFence>,
        ) -> Result<
            meerkat_runtime::store::FencedMachineLifecycleCasOutcome,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .compare_and_swap_machine_lifecycle_with_fence(
                    runtime_id,
                    expected,
                    replacement,
                    write_fence,
                )
                .await
        }

        async fn commit_session_snapshot(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            session_delta: meerkat_runtime::store::SerializedSessionSnapshot,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            meerkat_runtime::RuntimeStore::commit_session_snapshot(
                self.inner.as_ref(),
                runtime_id,
                session_delta,
            )
            .await
        }

        async fn commit_prepared_whole_blob_rewrite_boundary(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            boundary: meerkat_runtime::store::PreparedWholeBlobRewriteStoreParts,
        ) -> Result<
            meerkat_runtime::store::WholeBlobStoreAuthority,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .commit_prepared_whole_blob_rewrite_boundary(runtime_id, boundary)
                .await
        }

        async fn atomic_apply(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            session_delta: Option<meerkat_runtime::store::SerializedSessionSnapshot>,
            receipt: meerkat_core::lifecycle::RunBoundaryReceipt,
            input_updates: Vec<meerkat_runtime::input_state::InputStatePersistenceRecord>,
            session_store_key: Option<SessionId>,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            meerkat_runtime::RuntimeStore::atomic_apply(
                self.inner.as_ref(),
                runtime_id,
                session_delta,
                receipt,
                input_updates,
                session_store_key,
            )
            .await
        }

        async fn atomic_apply_with_machine_lifecycle(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            session_delta: meerkat_runtime::store::SerializedSessionSnapshot,
            receipt: meerkat_core::lifecycle::RunBoundaryReceipt,
            machine_lifecycle: meerkat_runtime::store::MachineLifecycleCommit,
            input_updates: Vec<meerkat_runtime::input_state::InputStatePersistenceRecord>,
            session_store_key: SessionId,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            self.inner
                .atomic_apply_with_machine_lifecycle(
                    runtime_id,
                    session_delta,
                    receipt,
                    machine_lifecycle,
                    input_updates,
                    session_store_key,
                )
                .await
        }

        async fn load_input_states(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<Vec<meerkat_runtime::InputStateRow>, meerkat_runtime::RuntimeStoreError>
        {
            meerkat_runtime::RuntimeStore::load_input_states(self.inner.as_ref(), runtime_id).await
        }

        async fn load_input_states_with_versions(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<
            meerkat_runtime::store::PreparedRecoveryInputSnapshot,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner.load_input_states_with_versions(runtime_id).await
        }

        async fn load_boundary_receipt(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            run_id: &meerkat_core::RunId,
            sequence: u64,
        ) -> Result<
            Option<meerkat_core::lifecycle::RunBoundaryReceipt>,
            meerkat_runtime::RuntimeStoreError,
        > {
            meerkat_runtime::RuntimeStore::load_boundary_receipt(
                self.inner.as_ref(),
                runtime_id,
                run_id,
                sequence,
            )
            .await
        }

        async fn load_committed_boundary_receipts(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            run_id: &meerkat_core::RunId,
        ) -> Result<
            Vec<meerkat_core::lifecycle::RunBoundaryReceipt>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_committed_boundary_receipts(runtime_id, run_id)
                .await
        }

        async fn load_durable_tail_recovery_receipts(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            run_id: &meerkat_core::RunId,
        ) -> Result<
            Vec<meerkat_runtime::store::PreparedRecoveryReceiptSource>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_durable_tail_recovery_receipts(runtime_id, run_id)
                .await
        }

        async fn load_committed_recovery_boundary(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            candidate_id: &str,
        ) -> Result<
            Option<meerkat_runtime::store::CommittedRecoveryBoundary>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_committed_recovery_boundary(runtime_id, candidate_id)
                .await
        }

        async fn load_session_snapshot(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<Option<std::sync::Arc<Vec<u8>>>, meerkat_runtime::RuntimeStoreError> {
            meerkat_runtime::RuntimeStore::load_session_snapshot(self.inner.as_ref(), runtime_id)
                .await
        }

        async fn load_pending_compaction_projections(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<Vec<meerkat_core::CompactionProjectionIntent>, meerkat_runtime::RuntimeStoreError>
        {
            meerkat_runtime::RuntimeStore::load_pending_compaction_projections(
                self.inner.as_ref(),
                runtime_id,
            )
            .await
        }

        async fn mark_compaction_projection_finalized(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            projection: &meerkat_core::CompactionProjectionId,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            meerkat_runtime::RuntimeStore::mark_compaction_projection_finalized(
                self.inner.as_ref(),
                runtime_id,
                projection,
            )
            .await
        }

        async fn clear_session_snapshot(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            meerkat_runtime::RuntimeStore::clear_session_snapshot(self.inner.as_ref(), runtime_id)
                .await
        }

        async fn replace_session_snapshot_if_current(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected_current: &[u8],
            replacement: Vec<u8>,
        ) -> Result<bool, meerkat_runtime::RuntimeStoreError> {
            meerkat_runtime::RuntimeStore::replace_session_snapshot_if_current(
                self.inner.as_ref(),
                runtime_id,
                expected_current,
                replacement,
            )
            .await
        }

        async fn clear_session_snapshot_if_current(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected_current: &[u8],
        ) -> Result<bool, meerkat_runtime::RuntimeStoreError> {
            meerkat_runtime::RuntimeStore::clear_session_snapshot_if_current(
                self.inner.as_ref(),
                runtime_id,
                expected_current,
            )
            .await
        }

        async fn is_runtime_projection_quarantined(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<bool, meerkat_runtime::RuntimeStoreError> {
            self.inner
                .is_runtime_projection_quarantined(runtime_id)
                .await
        }

        async fn persist_input_state(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            state: &meerkat_runtime::input_state::InputStatePersistenceRecord,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            meerkat_runtime::RuntimeStore::persist_input_state(
                self.inner.as_ref(),
                runtime_id,
                state,
            )
            .await
        }

        async fn persist_input_states_atomically(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            states: &[meerkat_runtime::input_state::InputStatePersistenceRecord],
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            self.inner
                .persist_input_states_atomically(runtime_id, states)
                .await
        }

        async fn compare_and_swap_input_states_atomically(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected: &[meerkat_runtime::input_state::StoredInputState],
            replacements: &[meerkat_runtime::input_state::InputStatePersistenceRecord],
        ) -> Result<
            meerkat_runtime::store::InputStateBatchCasOutcome,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .compare_and_swap_input_states_atomically(runtime_id, expected, replacements)
                .await
        }

        async fn compare_and_swap_input_states_atomically_with_fence(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected: &[meerkat_runtime::input_state::StoredInputState],
            replacements: &[meerkat_runtime::input_state::InputStatePersistenceRecord],
            write_fence: Arc<dyn meerkat_runtime::store::RuntimeStoreWriteFence>,
        ) -> Result<
            meerkat_runtime::store::FencedInputStateBatchCasOutcome,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .compare_and_swap_input_states_atomically_with_fence(
                    runtime_id,
                    expected,
                    replacements,
                    write_fence,
                )
                .await
        }

        async fn compare_and_swap_recovery_input_states_atomically(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected_revision: meerkat_runtime::store::RecoveryInputSetRevision,
            mutations: &[meerkat_runtime::store::RecoveryInputStateMutation],
        ) -> Result<
            meerkat_runtime::store::InputStateBatchCasOutcome,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .compare_and_swap_recovery_input_states_atomically(
                    runtime_id,
                    expected_revision,
                    mutations,
                )
                .await
        }

        async fn compare_and_swap_recovery_input_states_atomically_with_fence(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            expected_revision: meerkat_runtime::store::RecoveryInputSetRevision,
            mutations: &[meerkat_runtime::store::RecoveryInputStateMutation],
            write_fence: Arc<dyn meerkat_runtime::store::RuntimeStoreWriteFence>,
        ) -> Result<
            meerkat_runtime::store::FencedInputStateBatchCasOutcome,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .compare_and_swap_recovery_input_states_atomically_with_fence(
                    runtime_id,
                    expected_revision,
                    mutations,
                    write_fence,
                )
                .await
        }

        async fn load_input_state(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            input_id: &meerkat_core::InputId,
        ) -> Result<
            Option<meerkat_runtime::input_state::StoredInputState>,
            meerkat_runtime::RuntimeStoreError,
        > {
            meerkat_runtime::RuntimeStore::load_input_state(
                self.inner.as_ref(),
                runtime_id,
                input_id,
            )
            .await
        }

        async fn load_input_state_by_idempotency_key(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            key: &meerkat_runtime::IdempotencyKey,
        ) -> Result<
            Option<meerkat_runtime::store::ExactInputStateObservation>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_input_state_by_idempotency_key(runtime_id, key)
                .await
        }

        async fn load_input_states_by_ids(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            input_ids: &[meerkat_core::InputId],
        ) -> Result<
            Vec<Option<meerkat_runtime::input_state::StoredInputState>>,
            meerkat_runtime::RuntimeStoreError,
        > {
            self.inner
                .load_input_states_by_ids(runtime_id, input_ids)
                .await
        }

        async fn load_pending_terminal_owner_ids_page(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            after: Option<&meerkat_core::InputId>,
            limit: usize,
        ) -> Result<Vec<meerkat_core::InputId>, meerkat_runtime::RuntimeStoreError> {
            self.inner
                .load_pending_terminal_owner_ids_page(runtime_id, after, limit)
                .await
        }

        async fn load_machine_lifecycle_record(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<Option<Vec<u8>>, meerkat_runtime::RuntimeStoreError> {
            meerkat_runtime::RuntimeStore::load_machine_lifecycle_record(
                self.inner.as_ref(),
                runtime_id,
            )
            .await
        }

        async fn commit_machine_lifecycle(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            commit: meerkat_runtime::store::MachineLifecycleCommit,
            input_states: &[meerkat_runtime::input_state::InputStatePersistenceRecord],
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            meerkat_runtime::RuntimeStore::commit_machine_lifecycle(
                self.inner.as_ref(),
                runtime_id,
                commit,
                input_states,
            )
            .await
        }

        async fn commit_unregister_finalization(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            finalization: meerkat_runtime::store::UnregisterFinalizationCommit,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            if self.fail_delete.swap(false, AtomicOrdering::AcqRel) {
                return Err(meerkat_runtime::RuntimeStoreError::WriteFailed(
                    "synthetic REST unregister cleanup failure".to_string(),
                ));
            }
            meerkat_runtime::RuntimeStore::commit_unregister_finalization(
                self.inner.as_ref(),
                runtime_id,
                finalization,
            )
            .await
        }

        async fn persist_ops_lifecycle(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            snapshot: &meerkat_runtime::PersistedOpsSnapshot,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            meerkat_runtime::RuntimeStore::persist_ops_lifecycle(
                self.inner.as_ref(),
                runtime_id,
                snapshot,
            )
            .await
        }

        async fn initialize_ops_lifecycle_if_absent(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
            candidate: &meerkat_runtime::PersistedOpsSnapshot,
        ) -> Result<meerkat_runtime::PersistedOpsSnapshot, meerkat_runtime::RuntimeStoreError>
        {
            meerkat_runtime::RuntimeStore::initialize_ops_lifecycle_if_absent(
                self.inner.as_ref(),
                runtime_id,
                candidate,
            )
            .await
        }

        async fn load_ops_lifecycle(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<Option<meerkat_runtime::PersistedOpsSnapshot>, meerkat_runtime::RuntimeStoreError>
        {
            meerkat_runtime::RuntimeStore::load_ops_lifecycle(self.inner.as_ref(), runtime_id).await
        }

        async fn delete_ops_lifecycle(
            &self,
            runtime_id: &meerkat_runtime::LogicalRuntimeId,
        ) -> Result<(), meerkat_runtime::RuntimeStoreError> {
            if self.fail_delete.swap(false, AtomicOrdering::AcqRel) {
                return Err(meerkat_runtime::RuntimeStoreError::WriteFailed(
                    "synthetic REST unregister cleanup failure".to_string(),
                ));
            }
            meerkat_runtime::RuntimeStore::delete_ops_lifecycle(self.inner.as_ref(), runtime_id)
                .await
        }

        async fn list_runtimes_with_recovery_work(
            &self,
        ) -> Result<Vec<meerkat_runtime::LogicalRuntimeId>, meerkat_runtime::RuntimeStoreError>
        {
            meerkat_runtime::RuntimeStore::list_runtimes_with_recovery_work(self.inner.as_ref())
                .await
        }
    }

    #[tokio::test]
    async fn rest_new_runtime_compensation_combines_cleanup_failure_and_remains_retryable() {
        let inner = Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let store = Arc::new(FailDeleteOpsLifecycleOnceStore {
            inner: Arc::clone(&inner),
            fail_delete: AtomicBool::new(true),
        });
        let adapter = meerkat_runtime::MeerkatMachine::persistent(
            store as Arc<dyn meerkat_runtime::RuntimeStore>,
            Arc::new(meerkat_store::MemoryBlobStore::new()),
        )
        .expect("construct runtime authority");
        let session_id = SessionId::new();
        let runtime_id = meerkat_runtime::LogicalRuntimeId::for_session(&session_id);
        let snapshot = meerkat_runtime::RuntimeOpsLifecycleRegistry::new()
            .capture_persistence_snapshot(
                meerkat_core::RuntimeEpochId::new(),
                &meerkat_core::EpochCursorState::new(),
            )
            .expect("capture ops lifecycle snapshot");
        meerkat_runtime::RuntimeStore::persist_ops_lifecycle(
            inner.as_ref(),
            &runtime_id,
            &snapshot,
        )
        .await
        .expect("persist ops lifecycle snapshot");
        adapter
            .register_session(session_id.clone())
            .await
            .expect("register persistent runtime");
        let primary = SessionError::Agent(meerkat_core::AgentError::InternalError(
            "synthetic REST materialization failure".to_string(),
        ));

        let error = unregister_runtime_adapter_if_new_after_session_error(
            &adapter,
            &session_id,
            false,
            primary,
        )
        .await;
        let message = error.to_string();
        assert!(
            message.contains("synthetic REST materialization failure"),
            "combined error must retain primary failure: {message}"
        );
        assert!(
            message.contains("synthetic REST unregister cleanup failure"),
            "combined error must retain cleanup failure: {message}"
        );
        assert!(
            adapter.contains_session(&session_id).await,
            "failed unregister must retain runtime registration for retry"
        );

        unregister_runtime_adapter_if_new(&adapter, &session_id, false)
            .await
            .expect("retry should complete retained unregister work");
        assert!(
            !adapter.contains_session(&session_id).await,
            "successful retry must remove runtime registration"
        );
    }

    /// Test-side view of the canonical create-session default model: resolved
    /// per call from the state's current config (the `AppState` no longer
    /// carries a default-model mirror).
    async fn resolved_default_model(state: &AppState) -> String {
        resolve_default_model(state)
            .await
            .expect("default model must resolve")
    }

    /// Regression: a serialization fault on an authoritative SSE payload must
    /// surface AS a fault — an `error` event carrying the typed cause — never a
    /// fabricated success-shaped event (the old `json!({"type":"unknown"})`
    /// launder) nor an empty data frame (`unwrap_or_default()`).
    #[tokio::test]
    async fn archive_runtime_readiness_preserves_503_and_exact_reason() {
        let response = archive_session_error_to_api_error(
            "retained-session",
            SessionError::RuntimeUnavailable {
                reason: meerkat_core::authorization::ControllerReadinessFailure::Busy,
            },
        )
        .into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["code"], "SESSION_RUNTIME_UNAVAILABLE");
        assert_eq!(body["details"]["reason"]["kind"], "busy");
    }

    #[test]
    fn sse_serialization_fault_surfaces_as_error_event_not_fake_success() {
        // A real serde_json::Error from a failed parse stands in for the
        // serialization fault the SSE path now propagates.
        let err = serde_json::from_str::<serde_json::Value>("{not json}")
            .expect_err("invalid JSON must fail to parse");

        let data = sse_serialization_error_data(&err);

        // Event type is the dedicated error channel, not a session/agent event.
        assert_eq!(SSE_SERIALIZATION_ERROR_EVENT, "error");

        // Payload is an explicit fault carrying the typed cause...
        let parsed: serde_json::Value =
            serde_json::from_str(&data).expect("error payload must be valid JSON");
        assert_eq!(parsed["error"], "event_serialization_failed");
        assert!(
            parsed["message"].as_str().is_some_and(|m| !m.is_empty()),
            "typed cause must be carried in `message`, got: {data}"
        );

        // ...and is NOT a fabricated success-shaped event.
        assert_ne!(
            parsed["payload"]["type"], "unknown",
            "must not launder into a fabricated `unknown` success event"
        );
        assert!(
            !data.is_empty(),
            "must not launder into an empty data frame"
        );
    }

    async fn runtime_terminated_completion_handle(
        adapter: &Arc<meerkat_runtime::meerkat_machine::MeerkatMachine>,
        session_id: &SessionId,
        reason: &str,
    ) -> meerkat_runtime::CompletionHandle {
        adapter
            .register_session(session_id.clone())
            .await
            .expect("test machine should register runtime authority");
        let input = meerkat_runtime::Input::Prompt(meerkat_runtime::PromptInput::new(
            "pending completion fixture",
            None,
        ));
        let (_outcome, handle) = adapter
            .accept_input_with_completion(session_id, input)
            .await
            .expect("test machine should accept pending completion input");
        let handle = handle.expect("pending completion input should return a completion handle");
        // Join the stop until terminal: the plain stop returns
        // `RuntimeStopInProgress` once its caller grace elapses under load.
        let registration = adapter
            .current_session_registration_witness(session_id)
            .await
            .expect("the fixture registration is current");
        adapter
            .stop_runtime_executor_until_terminal_if_current(&registration, reason)
            .await
            .expect("test machine should resolve pending completion as runtime terminated");
        handle
    }

    #[test]
    fn rest_peer_response_terminal_body_deserializes_typed_identity_and_correlation() {
        let body: RestPeerResponseTerminalBody = serde_json::from_value(json!({
            "peer_id": "00000000-0000-4000-8000-000000000161",
            "display_name": "analyst",
            "request_id": "00000000-0000-4000-8000-000000000162",
            "status": "completed",
            "result": {"ok": true},
        }))
        .unwrap();

        assert_eq!(
            body.peer_id.to_string(),
            "00000000-0000-4000-8000-000000000161"
        );
        assert_eq!(body.display_name.unwrap().as_str(), "analyst");
        assert_eq!(
            body.request_id.to_string(),
            "00000000-0000-4000-8000-000000000162"
        );
        assert_eq!(
            body.status,
            meerkat_contracts::PeerResponseTerminalStatusWire::Completed
        );
        assert_eq!(body.result["ok"], true);
    }

    #[test]
    fn rest_context_system_notice_projects_via_typed_notice() {
        let blocks = vec![meerkat_core::types::SystemNoticeBlock::Comms {
            sender_taint: None,
            kind: meerkat_core::types::CommsNoticeKind::ResponseTerminal,
            direction: meerkat_core::types::SystemNoticeDirection::Incoming,
            peer: None,
            request_id: Some("req-1".to_string()),
            intent: Some("checksum_token".to_string()),
            status: Some("completed".to_string()),
            summary: Some("Peer terminal response".to_string()),
            payload: None,
            content: Vec::new(),
            delivery_id: None,
            in_reply_to: None,
        }];
        let content = CoreRenderable::SystemNotice {
            kind: meerkat_core::types::SystemNoticeKind::Comms,
            body: Some("Peer terminal response context".to_string()),
            blocks: blocks.clone(),
        };

        assert_eq!(
            content.render_text(),
            meerkat_core::types::SystemNoticeMessage::with_blocks(
                meerkat_core::types::SystemNoticeKind::Comms,
                Some("Peer terminal response context".to_string()),
                blocks,
            )
            .model_projection_text()
        );
    }

    #[test]
    fn interrupt_noop_target_for_presence_tracks_authoritative_presence_only() {
        assert_eq!(
            interrupt_noop_target_for_presence(true),
            InterruptNoopTarget::Present
        );
        assert_eq!(
            interrupt_noop_target_for_presence(false),
            InterruptNoopTarget::Missing
        );
    }

    #[test]
    fn rest_peer_response_terminal_body_rejects_name_only_origin() {
        let err = serde_json::from_value::<RestPeerResponseTerminalBody>(json!({
            "peer_name": "analyst",
            "request_id": "00000000-0000-4000-8000-000000000162",
            "status": "completed",
            "result": null,
        }))
        .unwrap_err();

        assert!(
            err.to_string().contains("peer_id"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rest_peer_response_terminal_body_rejects_mixed_peer_name_origin() {
        let err = serde_json::from_value::<RestPeerResponseTerminalBody>(json!({
            "peer_id": "00000000-0000-4000-8000-000000000161",
            "peer_name": "analyst",
            "request_id": "00000000-0000-4000-8000-000000000162",
            "status": "completed",
            "result": null,
        }))
        .unwrap_err();

        assert!(
            err.to_string().contains("peer_name"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn rest_peer_response_terminal_body_rejects_stringly_request_id() {
        let err = serde_json::from_value::<RestPeerResponseTerminalBody>(json!({
            "peer_id": "00000000-0000-4000-8000-000000000161",
            "request_id": "req-1",
            "status": "completed",
            "result": null,
        }))
        .unwrap_err();

        assert!(
            err.to_string().contains("UUID") || err.to_string().contains("uuid"),
            "unexpected error: {err}"
        );
    }

    struct MockLlmClient;

    struct BlockingMockLlmClient {
        /// LLM calls that started, published before each call blocks.
        calls: Arc<tokio::sync::watch::Sender<usize>>,
        release: Arc<tokio::sync::Semaphore>,
    }

    struct ErrorLlmClient;

    fn provider_for_successful_rest_test_model(model: &str) -> meerkat_core::Provider {
        if model.starts_with("claude-") {
            meerkat_core::Provider::Anthropic
        } else if model.starts_with("gemini-") {
            meerkat_core::Provider::Gemini
        } else if model.starts_with("gpt-") || model.starts_with("o1-") {
            meerkat_core::Provider::OpenAI
        } else {
            meerkat_core::Provider::Other
        }
    }

    #[async_trait]
    impl LlmClient for MockLlmClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a LlmRequest,
        ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
            Box::pin(stream::iter(vec![
                Ok(LlmEvent::TextDelta {
                    delta: "ok".to_string(),
                    meta: None,
                }),
                Ok(LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        provider_for_successful_rest_test_model(&request.model),
                        &request.model,
                        meerkat_core::Usage::default(),
                    ),
                }),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                }),
            ]))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    #[async_trait]
    impl LlmClient for BlockingMockLlmClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a LlmRequest,
        ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
            let calls = Arc::clone(&self.calls);
            let release = Arc::clone(&self.release);
            Box::pin(async_stream::stream! {
                calls.send_modify(|calls| *calls += 1);
                let permit = release
                    .acquire()
                    .await
                    .expect("blocking mock release semaphore should stay open");
                drop(permit);
                yield Ok(LlmEvent::TextDelta {
                    delta: "ok".to_string(),
                    meta: None,
                });
                yield Ok(LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        provider_for_successful_rest_test_model(&request.model),
                        &request.model,
                        meerkat_core::Usage::default(),
                    ),
                });
                yield Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                });
            })
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    #[async_trait]
    impl LlmClient for ErrorLlmClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            _request: &'a LlmRequest,
        ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
            Box::pin(stream::iter(vec![Err(LlmError::Unknown {
                message: "boom".to_string(),
            })]))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    fn hooks_override_fixture() -> HookRunOverrides {
        serde_json::from_str::<HookRunOverrides>(
            meerkat_core::config::HOOK_RUN_OVERRIDES_FIXTURE_JSON,
        )
        .expect("hook override fixture must deserialize")
    }

    fn self_hosted_test_config(inline_video: bool) -> Config {
        let mut config = Config::default();
        config.self_hosted.servers.insert(
            "local".to_string(),
            SelfHostedServerConfig {
                transport: SelfHostedTransport::OpenAiCompatible,
                base_url: "http://127.0.0.1:11434".to_string(),
                api_style: SelfHostedApiStyle::ChatCompletions,
            },
        );
        config.self_hosted.models.insert(
            "gemma-4-e2b".to_string(),
            serde_json::from_value(json!({
                "server": "local",
                "remote_model": "gemma4:e2b",
                "display_name": "Gemma 4 E2B",
                "family": "gemma-4",
                "tier": "supported",
                "context_window": 128000,
                "max_output_tokens": 8192,
                "vision": true,
                "image_tool_results": true,
                "inline_video": inline_video,
                "supports_temperature": true,
                "supports_thinking": true,
                "supports_reasoning": true,
                "call_timeout_secs": 600
            }))
            .expect("self-hosted model config"),
        );
        config
    }

    fn inline_video_prompt() -> ContentInput {
        ContentInput::Blocks(vec![meerkat_core::ContentBlock::Video {
            media_type: "video/mp4".to_string(),
            duration_ms: 1_000,
            data: meerkat_core::VideoData::Inline {
                data: "AAAA".to_string(),
            },
        }])
    }

    fn validation_identity(provider: Provider, model: &str) -> SessionLlmIdentity {
        SessionLlmIdentity {
            model: model.to_string(),
            provider,
            self_hosted_server_id: None,
            provider_params: None,
            auth_binding: None,
        }
    }

    #[tokio::test]
    async fn rest_app_state_reopen_preserves_persistent_oauth_flow_authority() {
        let temp = TempDir::new().unwrap();
        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.selection = RealmSelection::Explicit {
            realm_id: "luc-194-rest-oauth".to_string(),
        };
        bootstrap.realm.backend_hint = Some("sqlite".to_string());
        bootstrap.realm.state_root = Some(temp.path().join("realms"));
        bootstrap.context.context_root = Some(temp.path().to_path_buf());
        bootstrap.context.user_config_root = Some(temp.path().join("user"));
        let target = meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::parse("dev").expect("valid realm fixture"),
            binding: meerkat_core::BindingId::parse("default_openai")
                .expect("valid binding fixture"),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        };
        let provider = meerkat_providers::oauth_flow::OAuthProviderIdentity::OpenAiChatGpt;
        let redirect_uri = "http://127.0.0.1:1455/callback";
        let state_token = {
            let state = AppState::load_from_with_bootstrap(
                temp.path().to_path_buf(),
                bootstrap.clone(),
                false,
                test_credential_store(temp.path()),
            )
            .await
            .unwrap();
            state
                .oauth_flow_authority()
                .start(
                    meerkat_core::AuthCredentialIdentity::from_auth_binding(&target),
                    meerkat_providers::oauth_flow::OAuthBrowserFlowIdentity::from(provider),
                    redirect_uri.to_string(),
                    "rest-persistent-verifier".to_string(),
                )
                .expect("persistent REST authority admits OAuth flow")
        };

        let reopened = AppState::load_from_with_bootstrap(
            temp.path().to_path_buf(),
            bootstrap,
            false,
            test_credential_store(temp.path()),
        )
        .await
        .unwrap();
        let flow = reopened
            .oauth_flow_authority()
            .consume(
                &state_token,
                &meerkat_core::AuthCredentialIdentity::from_auth_binding(&target),
                meerkat_providers::oauth_flow::OAuthBrowserFlowCompletion::from(provider),
                redirect_uri,
            )
            .expect("reopened REST state must preserve persistent OAuth authority");

        assert_eq!(flow.pkce_verifier, "rest-persistent-verifier");
    }

    #[tokio::test]
    async fn rest_apply_does_not_rematerialize_session_lost_after_preparation() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let created = state
            .session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(&state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("create session");
        let session_id = created.session_id;
        ensure_rest_session_runtime_executor(&state, &session_id)
            .await
            .expect("prepare REST runtime executor");
        state
            .session_service
            .discard_live_session(&session_id)
            .await
            .expect("simulate live session loss after preparation");

        let primitive =
            RunPrimitive::StagedInput(meerkat_core::lifecycle::run_primitive::StagedRunInput {
                boundary: RunApplyBoundary::RunCheckpoint,
                appends: vec![meerkat_core::lifecycle::run_primitive::ConversationAppend {
                    runtime_source: None,
                    role: meerkat_core::lifecycle::run_primitive::ConversationAppendRole::User,
                    content: CoreRenderable::Text {
                        text: "must not rematerialize from apply".to_string(),
                    },
                    identity: None,
                }],
                contributing_input_ids: vec![meerkat_core::lifecycle::InputId::new()],
                turn_metadata: Some(
                    meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                        execution_kind: Some(
                            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                        ),
                        ..Default::default()
                    },
                ),
            });
        let mut executor =
            RestSessionRuntimeExecutor::new(state.runtime_executor_context(), session_id.clone());
        let error = CoreExecutor::apply(&mut executor, meerkat_core::RunId::new(), primitive)
            .await
            .expect_err("post-preparation loss must surface to runtime-loop handoff");
        assert!(error.requires_runtime_teardown());
        assert!(
            !state
                .session_service
                .has_live_session(&session_id)
                .await
                .expect("check live absence")
        );
        assert!(state.runtime_adapter.contains_session(&session_id).await);
        unregister_rest_runtime_until_terminal(&state.runtime_adapter, &session_id).await;
    }

    #[tokio::test]
    async fn rest_cold_start_materializes_before_non_empty_compaction_outbox_validation() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_id = create_deferred_rest_runtime_session(&state).await;
        state
            .session_service
            .discard_live_session(&session_id)
            .await
            .expect("discard live session");
        unregister_rest_runtime_until_terminal(&state.runtime_adapter, &session_id).await;

        let input_id = meerkat_core::lifecycle::InputId::new();
        let admission = state
            .session_service
            .reserve_runtime_turn_admission(&session_id)
            .await
            .expect("reserve cold REST recovery admission");
        insert_rest_runtime_pre_admission(
            &state.runtime_pre_admissions,
            session_id.clone(),
            input_id.clone(),
            admission,
        )
        .await
        .expect("record cold REST recovery admission");
        let registration_lock = rest_runtime_registration_lock(&state, &session_id);
        let registration_guard = registration_lock.mutex().lock().await;
        prepare_rest_session_runtime_executor_locked(&state, &session_id, &input_id)
            .await
            .expect("cold startup must materialize before attaching the runtime loop");
        drop(registration_guard);
        drop(registration_lock);

        let mut executor =
            RestSessionRuntimeExecutor::new(state.runtime_executor_context(), session_id.clone());
        let intent: meerkat_core::CompactionProjectionIntent =
            serde_json::from_value(serde_json::json!({
                "projection": {
                    "session_id": session_id,
                    "parent_revision": "cold-parent",
                    "revision": "cold-revision",
                    "commit_fingerprint": "sha256:rest-cold-start-outbox"
                },
                "summary_tokens": 3,
                "messages_before": 2,
                "messages_after": 1
            }))
            .expect("valid compaction intent fixture");
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            executor.reconcile_committed_compaction_projections(&[intent]),
        )
        .await
        .expect("cold non-empty outbox reconciliation must not deadlock")
        .expect_err("unbacked projection fixture must still fail closed");
        assert!(
            !error.to_string().contains("session not found"),
            "non-empty outbox must reach the materialized memory owner: {error}"
        );
        assert!(
            state
                .session_service
                .has_live_session(&session_id)
                .await
                .expect("check live session"),
            "startup reconciliation must materialize the durable memory owner first"
        );
    }

    #[cfg(feature = "mcp")]
    #[tokio::test]
    async fn rest_create_post_prepare_validation_failure_cleans_unpublished_state_without_request_context()
     {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let req: CreateSessionRequest = serde_json::from_value(json!({
            "prompt": "hello",
            "model": "gpt-5.4",
            "provider": "anthropic"
        }))
        .expect("valid REST create request fixture");

        let outcome = Box::pin(create_session_inner(&state, req, None, None)).await;
        match outcome {
            RequestTerminal::RespondWithoutPublish(Err(ApiError::BadRequest(message))) => {
                assert!(
                    message.contains("provider"),
                    "expected provider validation failure after prepare: {message}"
                );
            }
            other => panic!("expected bad request validation failure, got {other:?}"),
        }

        assert!(
            state.mcp_sessions.read().await.is_empty(),
            "post-prepare validation failure without request context should clean MCP state"
        );
    }

    async fn create_archived_stale_rest_runtime_session(state: &AppState) -> SessionId {
        let pre_session = Session::new();
        let session_id = pre_session.id().clone();
        let bindings = state
            .runtime_adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("runtime bindings should prepare");
        state
            .session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    resume_session: Some(pre_session),
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("deferred session create should succeed");
        state
            .session_service
            .archive_with_machine_protocol(
                &session_id,
                MachineSessionArchiveProtocol::from_machine(state.runtime_adapter.as_ref()),
            )
            .await
            .expect("archive should retire through machine authority");
        assert!(
            state.runtime_adapter.contains_session(&session_id).await,
            "machine archive leaves a retired runtime registration for cleanup"
        );
        session_id
    }

    async fn try_create_deferred_rest_runtime_session(
        state: &AppState,
    ) -> Result<SessionId, SessionError> {
        let pre_session = Session::new();
        let session_id = pre_session.id().clone();
        let bindings = state
            .runtime_adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("runtime bindings should prepare");
        let created = match state
            .session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    resume_session: Some(pre_session),
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
        {
            Ok(created) => created,
            Err(err) => {
                if let Err(cleanup_error) =
                    state.runtime_adapter.unregister_session(&session_id).await
                {
                    return Err(SessionError::Agent(
                        meerkat_core::AgentError::InternalError(format!(
                            "{err}; additionally failed to unregister prepared runtime session: {cleanup_error}"
                        )),
                    ));
                }
                return Err(err);
            }
        };
        Ok(created.session_id)
    }

    /// The executor contract for the REST session executor: a boundary
    /// cancel the runtime loop applies while no run is active is a no-op, so
    /// the session keeps serving input.
    #[tokio::test]
    async fn rest_session_executor_idle_boundary_cancel_conformance() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_id = create_deferred_rest_runtime_session(&state).await;
        ensure_rest_session_runtime_executor(&state, &session_id)
            .await
            .expect("attach the REST runtime executor");
        meerkat_runtime::assert_idle_boundary_cancel_keeps_the_session_serving(
            &state.runtime_adapter,
            &session_id,
        )
        .await;
        unregister_rest_runtime_until_terminal(&state.runtime_adapter, &session_id).await;
    }

    async fn create_deferred_rest_runtime_session(state: &AppState) -> SessionId {
        try_create_deferred_rest_runtime_session(state)
            .await
            .expect("deferred session create should succeed")
    }

    #[cfg(feature = "mob")]
    async fn insert_rest_archive_partial_destroy_mob(
        mob_state: &Arc<meerkat_mob_mcp::MobMcpState>,
        owner_session_id: &str,
    ) -> meerkat_mob::MobId {
        insert_rest_archive_partial_destroy_mob_with_events(mob_state, owner_session_id)
            .await
            .0
    }

    #[cfg(feature = "mob")]
    async fn insert_rest_archive_partial_destroy_mob_with_events(
        mob_state: &Arc<meerkat_mob_mcp::MobMcpState>,
        owner_session_id: &str,
    ) -> (
        meerkat_mob::MobId,
        Arc<meerkat_mob::store::InMemoryMobEventStore>,
    ) {
        // Unique per owner session: two tests share this helper, and a mob's
        // supervisor registers `<mob_id>/__mob_supervisor__` in the
        // process-global in-process comms registry, so a shared id collides
        // (`ParticipantNameOccupied`) when threaded `cargo test` overlaps them.
        let mob_id = meerkat_mob::MobId::from(format!(
            "rest-session-archive-partial-destroy-{owner_session_id}"
        ));
        let mut definition = meerkat_mob::MobDefinition::explicit(mob_id.clone());
        definition.profiles.insert(
            meerkat_mob::ProfileName::from("worker"),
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
                tools: meerkat_mob::ToolConfig::default(),
                peer_description: "worker".to_string(),
                external_addressable: false,
                backend: None,
                runtime_mode: meerkat_mob::MobRuntimeMode::TurnDriven,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            })),
        );
        let owner_session_id =
            SessionId::parse(owner_session_id).expect("valid owner bridge session id");
        let events = Arc::new(meerkat_mob::store::InMemoryMobEventStore::new());
        events.fail_clear_until_allowed();
        let storage = meerkat_mob::MobStorage::with_events(events.clone());
        let handle = meerkat_mob::MobBuilder::new(definition, storage)
            .with_owner_bridge_session_create_authority(owner_session_id, true, false)
            .with_session_service(mob_state.session_service())
            .allow_ephemeral_sessions(true)
            .create()
            .await
            .expect("create archive-owned mob with failing event clear");
        mob_state.mob_insert_handle(mob_id.clone(), handle).await;
        (mob_id, events)
    }

    #[cfg(feature = "mob")]
    async fn insert_rest_archive_live_member(
        mob_state: &Arc<meerkat_mob_mcp::MobMcpState>,
    ) -> (meerkat_mob::MobId, SessionId) {
        let mob_id = meerkat_mob::MobId::from("rest-session-archive-live-member");
        let mut definition = meerkat_mob::MobDefinition::explicit(mob_id.clone());
        definition.profiles.insert(
            meerkat_mob::ProfileName::from("worker"),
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
                    ..meerkat_mob::ToolConfig::default()
                },
                peer_description: "worker".to_string(),
                external_addressable: false,
                backend: None,
                runtime_mode: meerkat_mob::MobRuntimeMode::TurnDriven,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            })),
        );
        let handle = meerkat_mob::MobBuilder::new(definition, meerkat_mob::MobStorage::in_memory())
            .with_session_service(mob_state.session_service())
            .allow_ephemeral_sessions(true)
            .create()
            .await
            .expect("create live archive mob");
        let identity = meerkat_mob::AgentIdentity::from("worker-1");
        handle
            .spawn_spec(meerkat_mob::SpawnMemberSpec::new(
                meerkat_mob::ProfileName::from("worker"),
                identity.clone(),
            ))
            .await
            .expect("spawn live mob member");
        let bridge_session_id = handle
            .resolve_bridge_session_id(&identity)
            .await
            .expect("turn-driven worker should have a bridge session");
        mob_state.mob_insert_handle(mob_id.clone(), handle).await;
        (mob_id, bridge_session_id)
    }

    async fn load_rest_state_with_capacity(temp: &TempDir, max_sessions: usize) -> AppState {
        let realm_id = "rest-capacity-test";
        let realms_root = temp.path().join("realms");
        let realm_root = realms_root.join(realm_id);
        tokio::fs::create_dir_all(&realm_root)
            .await
            .expect("create realm config dir");
        tokio::fs::write(
            realm_root.join("config.toml"),
            format!("[limits]\nmax_sessions = {max_sessions}\n"),
        )
        .await
        .expect("write rest capacity config");

        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.state_root = Some(realms_root);
        bootstrap.realm.selection = meerkat_core::RealmSelection::Explicit {
            realm_id: realm_id.to_string(),
        };
        bootstrap.context.context_root = Some(temp.path().to_path_buf());
        bootstrap.context.user_config_root = Some(temp.path().join("user"));
        AppState::load_from_with_bootstrap(
            temp.path().to_path_buf(),
            bootstrap,
            false,
            test_credential_store(temp.path()),
        )
        .await
        .expect("load rest app state with capacity")
    }

    async fn create_completed_rest_runtime_session(state: &AppState) -> SessionId {
        let pre_session = Session::new();
        let session_id = pre_session.id().clone();
        let bindings = state
            .runtime_adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("runtime bindings should prepare");
        let (request, initial_turn) =
            split_runtime_backed_eager_create_request(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::RunImmediately,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    resume_session: Some(pre_session),
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    ..Default::default()
                }),
                labels: None,
            });
        let created = state
            .session_service
            .create_session(request)
            .await
            .expect("deferred session create should succeed");
        let initial_turn =
            initial_turn.expect("runtime-backed eager fixture should split an initial turn");
        let completed = run_runtime_backed_initial_turn_with_machine(
            &state.session_service,
            &state.runtime_adapter,
            &created.session_id,
            initial_turn,
        )
        .await
        .expect("initial service turn should commit through machine receipt");
        ensure_rest_session_runtime_executor(state, &created.session_id)
            .await
            .expect("REST runtime executor should attach");
        completed.session_id
    }

    async fn unregister_rest_runtime_session_until_terminal_for_test(
        state: &AppState,
        session_id: &SessionId,
    ) {
        unregister_rest_runtime_until_terminal(&state.runtime_adapter, session_id).await;
    }

    /// Unregister `session_id`'s exact current runtime registration and join
    /// its teardown saga until terminal. A plain `unregister_session` returns
    /// `UnregisterInProgress` once its 2 s caller grace elapses while the saga
    /// keeps running (issue #1104), which a loaded threaded `cargo test` run
    /// reaches; a test that needs the registration gone joins the saga.
    async fn unregister_rest_runtime_until_terminal(
        adapter: &meerkat_runtime::meerkat_machine::MeerkatMachine,
        session_id: &SessionId,
    ) {
        let Some(registration) = adapter
            .current_session_registration_witness(session_id)
            .await
        else {
            return;
        };
        adapter
            .unregister_session_registration_until_terminal_if_current(&registration)
            .await
            .expect("exact registration teardown reaches terminal completion");
    }

    #[cfg(feature = "comms")]
    async fn create_completed_rest_runtime_comms_session(state: &AppState) -> SessionId {
        let pre_session = Session::new();
        let session_id = pre_session.id().clone();
        let bindings = state
            .runtime_adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("runtime bindings should prepare");
        let (request, initial_turn) =
            split_runtime_backed_eager_create_request(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::RunImmediately,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    resume_session: Some(pre_session),
                    comms_name: Some("rest-capacity-target".to_string()),
                    keep_alive: false,
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    ..Default::default()
                }),
                labels: None,
            });
        let created = state
            .session_service
            .create_session(request)
            .await
            .expect("deferred comms session create should succeed");
        let initial_turn =
            initial_turn.expect("runtime-backed eager fixture should split an initial turn");
        let completed = run_runtime_backed_initial_turn_with_machine(
            &state.session_service,
            &state.runtime_adapter,
            &created.session_id,
            initial_turn,
        )
        .await
        .expect("initial comms service turn should commit through machine receipt");
        ensure_rest_session_runtime_executor(state, &created.session_id)
            .await
            .expect("REST runtime executor should attach");
        completed.session_id
    }

    /// Wait until the blocking mock has started `expected` LLM calls. The
    /// count is published before each call blocks, so this is a typed signal;
    /// the deadline is only a failure backstop.
    async fn wait_for_rest_llm_calls(
        calls: &tokio::sync::watch::Sender<usize>,
        expected: usize,
        description: &str,
    ) {
        let mut started = calls.subscribe();
        tokio::time::timeout(
            std::time::Duration::from_secs(30),
            started.wait_for(|started| *started >= expected),
        )
        .await
        .unwrap_or_else(|_| panic!("{description}: expected at least {expected} LLM calls"))
        .expect("the blocking mock's call counter outlives the test");
    }

    async fn wait_for_rest_runtime_pre_admission(state: &AppState, session_id: &SessionId) {
        for _ in 0..200 {
            let has_pre_admission = state
                .runtime_pre_admissions
                .lock()
                .await
                .get(session_id)
                .is_some_and(|entries| !entries.is_empty());
            if has_pre_admission {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("runtime pre-admission was not registered for {session_id}");
    }

    #[tokio::test]
    async fn rest_archived_runtime_input_webhooks_reject_and_unregister_stale_runtime() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));

        let generic_session_id = create_archived_stale_rest_runtime_session(&state).await;
        let generic_input = make_runtime_external_event_input(
            "archived_webhook_input",
            json!({"archived": true}),
            None,
            None,
        )
        .expect("external event input");
        let generic_rejected = admit_runtime_input_via_webhook(
            &state,
            &generic_session_id,
            generic_input,
            WebhookAdmissionMode::WithoutWake,
        )
        .await
        .expect_err("archived external event webhook should reject");
        assert_eq!(generic_rejected.status(), StatusCode::NOT_FOUND);
        assert!(
            !state
                .runtime_adapter
                .contains_session(&generic_session_id)
                .await,
            "archived external event webhook should unregister stale runtime state"
        );

        let peer_session_id = create_archived_stale_rest_runtime_session(&state).await;
        let peer_input = meerkat_runtime::peer_response_terminal_input(
            meerkat_core::comms::PeerId::new(),
            None,
            meerkat_core::PeerCorrelationId::from_uuid(uuid::Uuid::new_v4()),
            meerkat_contracts::PeerResponseTerminalStatusWire::Completed,
            json!({"archived": true}),
        );
        let peer_rejected = admit_runtime_input_via_webhook(
            &state,
            &peer_session_id,
            peer_input,
            WebhookAdmissionMode::Wakeful,
        )
        .await
        .expect_err("archived peer terminal webhook should reject");
        assert_eq!(peer_rejected.status(), StatusCode::NOT_FOUND);
        assert!(
            !state
                .runtime_adapter
                .contains_session(&peer_session_id)
                .await,
            "archived peer terminal webhook should unregister stale runtime state"
        );
    }

    /// A session read and a run stop on a session whose turn is in flight
    /// answer without waiting for that turn to end. The read observes the
    /// session task's published transcript authority instead of asking the
    /// busy task, and the stop's presence check never waits behind the run it
    /// is stopping. The mock LLM call is never released here: only the stop
    /// can end the run.
    #[tokio::test]
    async fn rest_read_and_stop_answer_while_the_turn_is_in_flight() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        // Bounds a failure only; the passing path never waits for it.
        const FAILURE_BOUND: std::time::Duration = std::time::Duration::from_mins(1);

        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 4).await;
        let calls = Arc::new(tokio::sync::watch::channel(0).0);
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        state.llm_client_override = Some(Arc::new(BlockingMockLlmClient {
            calls: Arc::clone(&calls),
            release: Arc::clone(&release),
        }));
        let session_id = create_deferred_rest_runtime_session(&state).await;

        let state_for_turn = state.clone();
        let turn_session_id = session_id.to_string();
        let running_turn = tokio::spawn(async move {
            let body_session_id = turn_session_id.clone();
            Box::pin(continue_session_inner(
                &state_for_turn,
                &turn_session_id,
                ContinueSessionRequest {
                    injected_context: None,
                    transient_turn_context: None,
                    session_id: body_session_id,
                    prompt: ContentInput::Text("hold the turn open".to_string()),
                    system_prompt: None,
                    output_schema: None,
                    structured_output_retries: None,
                    reasoning_effort: None,
                    keep_alive: None,
                    comms_name: None,
                    peer_meta: None,
                    verbose: false,
                    model: None,
                    provider: None,
                    auth_binding: None,
                    max_tokens: None,
                    hooks_override: None,
                    enable_web_search: None,
                    skill_refs: None,
                    turn_tool_overlay: None,
                    additional_instructions: None,
                },
                None,
            ))
            .await
        });
        wait_for_rest_llm_calls(&calls, 1, "the turn reaches the LLM").await;

        let app = router(state.clone());
        let read = tokio::time::timeout(
            FAILURE_BOUND,
            app.clone().oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri(format!("/sessions/{session_id}"))
                    .body(Body::empty())
                    .unwrap(),
            ),
        )
        .await
        .expect("a session read must not wait for the in-flight turn")
        .unwrap();
        assert_eq!(read.status(), StatusCode::OK);
        assert!(!running_turn.is_finished(), "the turn is still in flight");

        let post_stop = |run_id: String| {
            axum::http::Request::builder()
                .method("POST")
                .uri(format!("/sessions/{session_id}/runs/{run_id}/stop"))
                .header("content-type", "application/json")
                .body(Body::from(r#"{"reason":"stop the in-flight run"}"#))
                .unwrap()
        };
        let stop_receipt = |response: axum::response::Response| async move {
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
            serde_json::from_slice::<meerkat_contracts::StopRunResult>(&body)
                .expect("typed StopRunResult")
                .receipt
        };
        // A stale run id passes the presence check and reports the current run.
        let stale = meerkat_core::lifecycle::RunId::new().to_string();
        let probe = tokio::time::timeout(FAILURE_BOUND, app.clone().oneshot(post_stop(stale)))
            .await
            .expect("a stop's presence check must not wait for the in-flight turn")
            .unwrap();
        let current_run_id = match stop_receipt(probe).await {
            meerkat_contracts::WireRunStopReceipt::NotCurrent {
                current_run_id: Some(current_run_id),
                ..
            } => current_run_id,
            other => panic!("a stale run id reports the current run: {other:?}"),
        };
        assert!(!running_turn.is_finished(), "the turn is still in flight");

        // Stopping the exact current run reaches the interrupt and ends it.
        let stopped = tokio::time::timeout(
            FAILURE_BOUND,
            app.oneshot(post_stop(current_run_id.clone())),
        )
        .await
        .expect("stopping the in-flight run must not wait for it to end on its own")
        .unwrap();
        assert!(
            matches!(
                stop_receipt(stopped).await,
                meerkat_contracts::WireRunStopReceipt::Stopped { ref run_id, .. }
                    if run_id == &current_run_id
            ),
            "the exact run is stopped"
        );
        let _ = tokio::time::timeout(FAILURE_BOUND, running_turn).await;
        assert_eq!(
            release.available_permits(),
            0,
            "the LLM call was never released; the stop ended the run"
        );
    }

    /// A continue that arrives while another turn on the same session is
    /// running waits behind it and then runs its own turn; it is not refused
    /// as busy or conflicting.
    #[tokio::test]
    async fn rest_continue_while_a_turn_runs_waits_instead_of_busy() {
        // Bounds a failure only; the passing path never waits for it.
        const FAILURE_BOUND: std::time::Duration = std::time::Duration::from_secs(30);

        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 4).await;
        let calls = Arc::new(tokio::sync::watch::channel(0).0);
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        state.llm_client_override = Some(Arc::new(BlockingMockLlmClient {
            calls: Arc::clone(&calls),
            release: Arc::clone(&release),
        }));
        let session_id = create_deferred_rest_runtime_session(&state).await;
        let continue_turn = |prompt: &'static str| {
            let state = state.clone();
            let session_id = session_id.to_string();
            tokio::spawn(async move {
                Box::pin(continue_session_inner(
                    &state,
                    &session_id,
                    ContinueSessionRequest {
                        injected_context: None,
                        transient_turn_context: None,
                        session_id: session_id.clone(),
                        prompt: ContentInput::Text(prompt.to_string()),
                        system_prompt: None,
                        output_schema: None,
                        structured_output_retries: None,
                        reasoning_effort: None,
                        keep_alive: None,
                        comms_name: None,
                        peer_meta: None,
                        verbose: false,
                        model: None,
                        provider: None,
                        auth_binding: None,
                        max_tokens: None,
                        hooks_override: None,
                        enable_web_search: None,
                        skill_refs: None,
                        turn_tool_overlay: None,
                        additional_instructions: None,
                    },
                    None,
                ))
                .await
            })
        };

        let first = continue_turn("first running turn");
        wait_for_rest_llm_calls(&calls, 1, "the first turn reaches the LLM").await;
        let mut second = continue_turn("second continue");
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(300), &mut second)
                .await
                .is_err(),
            "a continue on a running session waits behind the running turn \
             instead of answering at once"
        );

        // The mock returns each permit after use, so one permit releases
        // both calls in turn.
        release.add_permits(1);
        let first = tokio::time::timeout(FAILURE_BOUND, first)
            .await
            .expect("the first turn finishes once released")
            .expect("first turn task");
        assert!(
            matches!(first, RequestTerminal::Publish(Ok(_))),
            "the first turn publishes its result: {first:?}"
        );
        let second = tokio::time::timeout(FAILURE_BOUND, second)
            .await
            .expect("the waiting continue finishes after the first turn")
            .expect("second turn task");
        assert!(
            matches!(second, RequestTerminal::Publish(Ok(_))),
            "the waiting continue publishes its own result: {second:?}"
        );
        assert_eq!(
            *calls.borrow(),
            2,
            "the waiting continue ran its own turn after the first one"
        );
    }

    /// One tracked `POST /sessions/{id}/messages` (with `X-Meerkat-Request-Id`)
    /// on a task: its status and JSON body.
    fn spawn_tracked_rest_continue(
        state: &AppState,
        session_id: &SessionId,
        request_id: &'static str,
        prompt: &'static str,
    ) -> tokio::task::JoinHandle<(StatusCode, Value)> {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let app = router(state.clone());
        let session_id = session_id.to_string();
        tokio::spawn(async move {
            let response = app
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(format!("/sessions/{session_id}/messages"))
                        .header("content-type", "application/json")
                        .header("x-meerkat-request-id", request_id)
                        .body(Body::from(
                            json!({ "session_id": session_id, "prompt": prompt }).to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
            (status, body)
        })
    }

    /// The REST server's graceful shutdown keeps a durable session's work for
    /// its next start. At the signal, before its HTTP drain, it unregisters
    /// every registration with the runtime's graceful disposition (Requeue on
    /// this persistent realm), and it cancels the requests still tracked only
    /// after the drain. The unregister alone answers both open tracked
    /// continues, the one running and the one queued behind it, with `409`
    /// `SESSION_NOT_RUNNING` and `requeued_across_stop`: neither is cancelled,
    /// and neither holds the drain open. A server started again on the realm
    /// runs each of them once when the session is opened again, ahead of the
    /// new continue.
    ///
    /// Unrun. The queued continue's answer needs only the requeue; the running
    /// continue's answer and its run at the next start also need the runtime
    /// stop to suspend a run that commits each round, and the start to resume
    /// it.
    ///
    /// The shutdown begins here only once the second continue is admitted and
    /// queued, so this row does not meet a continue that is still on its way
    /// to admission at the signal:
    /// `rest_graceful_shutdown_keeps_a_continue_on_its_way_to_admission` does.
    #[tokio::test]
    async fn rest_graceful_shutdown_keeps_a_durable_sessions_turns_for_the_next_start() {
        // Bounds a failure only; the passing path never waits for it.
        const FAILURE_BOUND: std::time::Duration = std::time::Duration::from_mins(1);

        let temp = TempDir::new().unwrap();
        let session_id = {
            let mut state = load_rest_state_with_capacity(&temp, 4).await;
            let calls = Arc::new(tokio::sync::watch::channel(0).0);
            let release = Arc::new(tokio::sync::Semaphore::new(0));
            state.llm_client_override = Some(Arc::new(BlockingMockLlmClient {
                calls: Arc::clone(&calls),
                release: Arc::clone(&release),
            }));
            let session_id = create_deferred_rest_runtime_session(&state).await;
            let running = spawn_tracked_rest_continue(
                &state,
                &session_id,
                "shutdown-running",
                "the running turn",
            );
            wait_for_rest_llm_calls(&calls, 1, "the running turn reaches the LLM").await;
            let ahead = state
                .runtime_adapter
                .list_active_inputs(&session_id)
                .await
                .expect("the running turn's input is active");
            assert_eq!(ahead.len(), 1, "only the running turn's input is active");
            let queued = spawn_tracked_rest_continue(
                &state,
                &session_id,
                "shutdown-queued",
                "the queued turn",
            );
            // The fact, not a time: the session holds two active inputs and
            // the second one is queued behind the running turn.
            wait_for_rest_queued_input(&state, &session_id, &ahead).await;

            // The server's shutdown at the signal, before its HTTP drain:
            // schedule delivery stops and the sessions unregister. That alone
            // answers both open requests, so the drain that follows does not
            // wait for their runs; nothing has been cancelled yet.
            state.shutdown_schedule_host().await;
            unregister_runtime_sessions_for_shutdown(&state).await;
            let running = tokio::time::timeout(FAILURE_BOUND, running)
                .await
                .expect("the running continue is answered by the unregister")
                .expect("running continue task");
            let queued = tokio::time::timeout(FAILURE_BOUND, queued)
                .await
                .expect("the queued continue is answered by the unregister")
                .expect("queued continue task");
            // After the drain: the second unregister pass, then the requests
            // still tracked are cancelled.
            unregister_runtime_sessions_for_shutdown(&state).await;
            state.request_executor.shutdown_and_abort_stragglers().await;
            let kept = |(status, body): &(StatusCode, Value)| {
                *status == StatusCode::CONFLICT
                    && body["code"] == "SESSION_NOT_RUNNING"
                    && body["details"]["kind"] == "requeued_across_stop"
            };
            assert!(
                kept(&running) && kept(&queued),
                "both tracked continues are kept across the stop, not cancelled: \
                 running={running:?} queued={queued:?}"
            );
            assert_eq!(*calls.borrow(), 1, "nothing ran after the stop");
            session_id
        };

        let mut reopened = load_rest_state_with_capacity(&temp, 4).await;
        reopened.llm_client_override = Some(Arc::new(MockLlmClient));
        let (status, body) = tokio::time::timeout(
            FAILURE_BOUND,
            spawn_tracked_rest_continue(
                &reopened,
                &session_id,
                "after-restart",
                "after the restart",
            ),
        )
        .await
        .expect("the continue after the restart finishes")
        .expect("continue task");
        assert_eq!(status, StatusCode::OK, "{body}");
        let session = reopened
            .session_service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the session")
            .expect("the session is committed");
        let user_rows: Vec<String> = session
            .messages()
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::User(user)
                    if !user.transcript_role.is_injected_context() =>
                {
                    Some(user.text_content())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            user_rows,
            ["the running turn", "the queued turn", "after the restart"],
            "the kept run and the kept prompt each run once at the next start, ahead of \
             the new continue"
        );
    }

    /// Wait until the session's REST runtime registration lock is observed
    /// held (`held`) or free. A request holds it from its first read of the
    /// session's registration until its input is admitted, so "held" is the
    /// fact that a request is between the two, and "free" that none is. The
    /// deadline is only a failure backstop.
    async fn wait_for_rest_runtime_registration_lock(
        state: &AppState,
        session_id: &SessionId,
        held: bool,
    ) {
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                let lock = state
                    .runtime_registration_locks
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(session_id)
                    .and_then(Weak::upgrade);
                let held_now = lock.is_some_and(|lock| lock.try_lock().is_err());
                if held_now == held {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap_or_else(|_| {
            panic!("the session's runtime registration lock is not observed held={held}")
        });
    }

    /// The REST server's graceful shutdown keeps a continue that is still on
    /// its way to admission when the signal arrives, and the turn that runs
    /// ahead of it. The order is a fact, not a time: the shutdown begins once
    /// the second continue holds the session's runtime registration lock,
    /// which a continue takes before its first read of the registration and
    /// holds until its prompt is admitted. The shutdown's unregister waits
    /// for that lock, so the prompt is admitted into the registration the
    /// shutdown then ends, stays queued for the next start, and its caller is
    /// answered `409` `SESSION_NOT_RUNNING` with `requeued_across_stop`, as
    /// the running turn's caller is. A server started again on the realm runs
    /// both once.
    ///
    /// Without the wait, the shutdown ended the registration between the
    /// request's reads and its admission, the request went on with what it
    /// had read, and neither the kept turn nor the new prompt was there at
    /// the next start; the new prompt's caller got a `500`.
    #[tokio::test]
    async fn rest_graceful_shutdown_keeps_a_continue_on_its_way_to_admission() {
        // Bounds a failure only; the passing path never waits for it.
        const FAILURE_BOUND: std::time::Duration = std::time::Duration::from_mins(1);

        let temp = TempDir::new().unwrap();
        let session_id = {
            let mut state = load_rest_state_with_capacity(&temp, 4).await;
            let calls = Arc::new(tokio::sync::watch::channel(0).0);
            let release = Arc::new(tokio::sync::Semaphore::new(0));
            state.llm_client_override = Some(Arc::new(BlockingMockLlmClient {
                calls: Arc::clone(&calls),
                release: Arc::clone(&release),
            }));
            let session_id = create_deferred_rest_runtime_session(&state).await;
            let running = spawn_tracked_rest_continue(
                &state,
                &session_id,
                "shutdown-running",
                "the running turn",
            );
            wait_for_rest_llm_calls(&calls, 1, "the running turn reaches the LLM").await;
            // The running turn's own request has let the lock go: only the
            // arriving continue can hold it from here on.
            wait_for_rest_runtime_registration_lock(&state, &session_id, false).await;
            let arriving = spawn_tracked_rest_continue(
                &state,
                &session_id,
                "shutdown-arriving",
                "the arriving turn",
            );
            wait_for_rest_runtime_registration_lock(&state, &session_id, true).await;

            state.shutdown_schedule_host().await;
            unregister_runtime_sessions_for_shutdown(&state).await;
            let running = tokio::time::timeout(FAILURE_BOUND, running)
                .await
                .expect("the running continue is answered by the unregister")
                .expect("running continue task");
            let arriving = tokio::time::timeout(FAILURE_BOUND, arriving)
                .await
                .expect("the arriving continue is answered by the unregister")
                .expect("arriving continue task");
            unregister_runtime_sessions_for_shutdown(&state).await;
            state.request_executor.shutdown_and_abort_stragglers().await;
            let kept = |(status, body): &(StatusCode, Value)| {
                *status == StatusCode::CONFLICT
                    && body["code"] == "SESSION_NOT_RUNNING"
                    && body["details"]["kind"] == "requeued_across_stop"
            };
            assert!(
                kept(&running) && kept(&arriving),
                "both tracked continues are kept across the stop: running={running:?} \
                 arriving={arriving:?}"
            );
            assert_eq!(*calls.borrow(), 1, "nothing ran after the stop");
            session_id
        };

        let mut reopened = load_rest_state_with_capacity(&temp, 4).await;
        reopened.llm_client_override = Some(Arc::new(MockLlmClient));
        let (status, body) = tokio::time::timeout(
            FAILURE_BOUND,
            spawn_tracked_rest_continue(
                &reopened,
                &session_id,
                "after-restart",
                "after the restart",
            ),
        )
        .await
        .expect("the continue after the restart finishes")
        .expect("continue task");
        assert_eq!(status, StatusCode::OK, "{body}");
        let session = reopened
            .session_service
            .load_authoritative_session(&session_id)
            .await
            .expect("load the session")
            .expect("the session is committed");
        let user_rows: Vec<String> = session
            .messages()
            .iter()
            .filter_map(|message| match message {
                meerkat_core::Message::User(user)
                    if !user.transcript_role.is_injected_context() =>
                {
                    Some(user.text_content())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            user_rows,
            ["the running turn", "the arriving turn", "after the restart"],
            "the kept run and the kept prompt each run once at the next start, ahead of \
             the new continue"
        );
    }

    #[tokio::test]
    async fn rest_peer_terminal_webhook_allows_running_target_when_capacity_full() {
        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 2).await;
        let calls = Arc::new(tokio::sync::watch::channel(0).0);
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        state.llm_client_override = Some(Arc::new(BlockingMockLlmClient {
            calls: Arc::clone(&calls),
            release: Arc::clone(&release),
        }));
        let target_session_id = create_deferred_rest_runtime_session(&state).await;

        let state_for_turn = state.clone();
        let target_for_turn = target_session_id.to_string();
        let running_turn = tokio::spawn(async move {
            let body_session_id = target_for_turn.clone();
            Box::pin(continue_session_inner(
                &state_for_turn,
                &target_for_turn,
                ContinueSessionRequest {
                    injected_context: None,
                    transient_turn_context: None,
                    session_id: body_session_id,
                    prompt: ContentInput::Text("block while peer terminal arrives".to_string()),
                    system_prompt: None,
                    output_schema: None,
                    structured_output_retries: None,
                    reasoning_effort: None,
                    keep_alive: None,
                    comms_name: None,
                    peer_meta: None,
                    verbose: false,
                    model: None,
                    provider: None,
                    auth_binding: None,
                    max_tokens: None,
                    hooks_override: None,
                    enable_web_search: None,
                    skill_refs: None,
                    turn_tool_overlay: None,
                    additional_instructions: None,
                },
                None,
            ))
            .await
        });

        wait_for_rest_llm_calls(&calls, 1, "running target turn should reach LLM").await;
        // The run that called the LLM is open, so the runtime is Running.
        assert!(
            matches!(
                state
                    .runtime_adapter
                    .runtime_state(&target_session_id)
                    .await,
                Ok(meerkat_runtime::RuntimeState::Running)
            ),
            "the target runtime is Running while its turn is inside the LLM call"
        );

        let mut filler_sessions = Vec::new();
        loop {
            match try_create_deferred_rest_runtime_session(&state).await {
                Ok(session_id) => filler_sessions.push(session_id),
                Err(err) if err.to_string().contains("Max sessions") => break,
                Err(err) => panic!("unexpected filler create error: {err:?}"),
            }
        }
        assert!(
            !filler_sessions.is_empty(),
            "test should fill at least one additional active admission"
        );

        let peer_input = meerkat_runtime::peer_response_terminal_input(
            meerkat_core::comms::PeerId::new(),
            None,
            meerkat_core::PeerCorrelationId::from_uuid(uuid::Uuid::new_v4()),
            meerkat_contracts::PeerResponseTerminalStatusWire::Completed,
            json!({"capacity": "full", "target": "running"}),
        );
        let webhook_state = state.clone();
        let webhook_session_id = target_session_id.clone();
        let webhook_task = tokio::spawn(async move {
            admit_runtime_input_via_webhook(
                &webhook_state,
                &webhook_session_id,
                peer_input,
                WebhookAdmissionMode::Wakeful,
            )
            .await
        });
        wait_for_rest_runtime_pre_admission(&state, &target_session_id).await;

        release.add_permits(1);
        let completed = tokio::time::timeout(std::time::Duration::from_secs(5), running_turn)
            .await
            .expect("running turn should complete after releasing mock LLM")
            .expect("running turn task should not panic");
        assert!(
            matches!(completed, RequestTerminal::Publish(Ok(_))),
            "running turn should publish successfully: {completed:?}"
        );

        let admitted = tokio::time::timeout(std::time::Duration::from_secs(15), webhook_task)
            .await
            .expect("peer terminal webhook should finish after the running turn releases")
            .expect("peer terminal webhook task should not panic");
        let admitted = match admitted {
            Ok(admitted) => admitted,
            Err(response) => {
                let status = response.status();
                let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                    .await
                    .expect("read failed webhook response");
                panic!(
                    "running target peer terminal webhook should bypass new-session capacity precheck: {status}: {}",
                    String::from_utf8_lossy(&body),
                );
            }
        };
        assert_eq!(admitted.0, StatusCode::ACCEPTED);

        release.add_permits(1);
    }

    #[tokio::test]
    async fn rest_peer_terminal_webhook_capacity_full_rejects_before_input_accept() {
        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 1).await;
        state.llm_client_override = Some(Arc::new(MockLlmClient));

        let target_session_id = create_completed_rest_runtime_session(&state).await;
        let mut filler_sessions = Vec::new();
        loop {
            match try_create_deferred_rest_runtime_session(&state).await {
                Ok(session_id) => filler_sessions.push(session_id),
                Err(err) if err.to_string().contains("Max sessions") => break,
                Err(err) => panic!("unexpected filler create error: {err:?}"),
            }
        }
        assert!(
            !filler_sessions.is_empty(),
            "test should fill at least one additional active admission"
        );

        let peer_input = meerkat_runtime::peer_response_terminal_input(
            meerkat_core::comms::PeerId::new(),
            None,
            meerkat_core::PeerCorrelationId::from_uuid(uuid::Uuid::new_v4()),
            meerkat_contracts::PeerResponseTerminalStatusWire::Completed,
            json!({"capacity": "full"}),
        );
        let rejected = admit_runtime_input_via_webhook(
            &state,
            &target_session_id,
            peer_input,
            WebhookAdmissionMode::Wakeful,
        )
        .await
        .expect_err("capacity-full peer terminal webhook should reject");
        assert_eq!(rejected.status(), StatusCode::CONFLICT);

        let active_inputs = state
            .runtime_adapter
            .list_active_inputs(&target_session_id)
            .await
            .expect("list active inputs");
        assert!(
            active_inputs.is_empty(),
            "capacity rejection must not enqueue peer terminal input: {active_inputs:?}"
        );
    }

    #[tokio::test]
    async fn rest_peer_terminal_webhook_reserves_active_admission_before_registration_lock() {
        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 1).await;
        state.llm_client_override = Some(Arc::new(MockLlmClient));

        let target_session_id = create_completed_rest_runtime_session(&state).await;
        let registration_lock = rest_runtime_registration_lock(&state, &target_session_id);
        let registration_guard = registration_lock.mutex().lock().await;

        let webhook_state = state.clone();
        let webhook_session_id = target_session_id.clone();
        let peer_input = meerkat_runtime::peer_response_terminal_input(
            meerkat_core::comms::PeerId::new(),
            None,
            meerkat_core::PeerCorrelationId::from_uuid(uuid::Uuid::new_v4()),
            meerkat_contracts::PeerResponseTerminalStatusWire::Completed,
            json!({"capacity": "lock-held"}),
        );
        let mut webhook_task = tokio::spawn(async move {
            admit_runtime_input_via_webhook(
                &webhook_state,
                &webhook_session_id,
                peer_input,
                WebhookAdmissionMode::Wakeful,
            )
            .await
        });

        tokio::select! {
            result = &mut webhook_task => {
                panic!("wakeful webhook completed before registration lock release: {result:?}");
            }
            () = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
        }
        wait_for_rest_runtime_pre_admission(&state, &target_session_id).await;

        let capacity_filler = try_create_deferred_rest_runtime_session(&state).await;
        assert!(
            capacity_filler
                .as_ref()
                .err()
                .is_some_and(|err| err.to_string().contains("Max sessions")),
            "blocked wakeful webhook must reserve active capacity before lock release: {capacity_filler:?}"
        );

        drop(registration_guard);
        drop(registration_lock);
        let admitted = tokio::time::timeout(std::time::Duration::from_secs(5), webhook_task)
            .await
            .expect("wakeful webhook should finish after lock release")
            .expect("wakeful webhook task should not panic")
            .expect("wakeful webhook should keep its reserved capacity after lock release");
        assert_eq!(admitted.0, StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn rest_continue_capacity_full_rejects_before_input_accept() {
        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 1).await;
        state.llm_client_override = Some(Arc::new(MockLlmClient));

        let target_session_id = create_completed_rest_runtime_session(&state).await;
        let _capacity_filler = create_deferred_rest_runtime_session(&state).await;

        let outcome = Box::pin(continue_session_inner(
            &state,
            &target_session_id.to_string(),
            ContinueSessionRequest {
                injected_context: None,
                transient_turn_context: None,
                session_id: target_session_id.to_string(),
                prompt: ContentInput::Text("must not enter runtime queue".to_string()),
                system_prompt: None,
                output_schema: None,
                structured_output_retries: None,
                reasoning_effort: None,
                keep_alive: None,
                comms_name: None,
                peer_meta: None,
                verbose: false,
                model: None,
                provider: None,
                auth_binding: None,
                max_tokens: None,
                hooks_override: None,
                enable_web_search: None,
                skill_refs: None,
                turn_tool_overlay: None,
                additional_instructions: None,
            },
            None,
        ))
        .await;

        match outcome {
            RequestTerminal::RespondWithoutPublish(Err(ApiError::Conflict(message))) => {
                assert!(
                    message.contains("Max sessions"),
                    "capacity rejection should mention max sessions: {message}"
                );
            }
            other => panic!("expected capacity conflict before runtime accept, got {other:?}"),
        }

        let active_inputs = state
            .runtime_adapter
            .list_active_inputs(&target_session_id)
            .await
            .expect("list active inputs");
        assert!(
            active_inputs.is_empty(),
            "capacity rejection must not enqueue continue input: {active_inputs:?}"
        );
    }

    #[tokio::test]
    async fn rest_continue_dropped_waiter_cleans_pre_admission_after_completion() {
        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 1).await;
        let calls = Arc::new(tokio::sync::watch::channel(0).0);
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        state.llm_client_override = Some(Arc::new(BlockingMockLlmClient {
            calls: Arc::clone(&calls),
            release: Arc::clone(&release),
        }));

        let target_session_id = create_deferred_rest_runtime_session(&state).await;
        let state_for_continue = state.clone();
        let target_for_continue = target_session_id.to_string();
        let continue_task = tokio::spawn(async move {
            Box::pin(continue_session_inner(
                &state_for_continue,
                &target_for_continue,
                ContinueSessionRequest {
                    injected_context: None,
                    transient_turn_context: None,
                    session_id: target_for_continue.clone(),
                    prompt: ContentInput::Text("complete after REST waiter drops".to_string()),
                    system_prompt: None,
                    output_schema: None,
                    structured_output_retries: None,
                    reasoning_effort: None,
                    keep_alive: None,
                    comms_name: None,
                    peer_meta: None,
                    verbose: false,
                    model: None,
                    provider: None,
                    auth_binding: None,
                    max_tokens: None,
                    hooks_override: None,
                    enable_web_search: None,
                    skill_refs: None,
                    turn_tool_overlay: None,
                    additional_instructions: None,
                },
                None,
            ))
            .await
        });

        wait_for_rest_llm_calls(&calls, 1, "continue should reach blocking LLM").await;
        continue_task.abort();
        let aborted = continue_task
            .await
            .expect_err("aborted REST continue task should report cancellation");
        assert!(aborted.is_cancelled());

        release.add_permits(1);
        let replacement = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                if state
                    .runtime_pre_admissions
                    .lock()
                    .await
                    .get(&target_session_id)
                    .is_none()
                {
                    match try_create_deferred_rest_runtime_session(&state).await {
                        Ok(session_id) => return session_id,
                        Err(err) if err.to_string().contains("Max sessions") => {}
                        Err(err) => panic!("unexpected replacement create error: {err:?}"),
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("dropped REST waiter should not leak pre-admission or active capacity");
        assert_ne!(
            replacement, target_session_id,
            "replacement should be a separate session admitted after cleanup"
        );
    }

    #[tokio::test]
    async fn rest_continue_rebuild_replaces_stale_stopped_projection() {
        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 1).await;
        state.llm_client_override = Some(Arc::new(MockLlmClient));

        let target_session_id = create_completed_rest_runtime_session(&state).await;
        state
            .session_service
            .discard_live_session(&target_session_id)
            .await
            .expect("discard live target session");
        unregister_rest_runtime_session_until_terminal_for_test(&state, &target_session_id).await;

        let runtime_store = state.session_service.runtime_store();
        let persisted_input = meerkat_runtime::Input::Prompt(meerkat_runtime::PromptInput::new(
            "conflicting recovered prompt",
            Some(
                meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                    execution_kind: Some(
                        meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                    ),
                    ..Default::default()
                },
            ),
        ));
        let policy = meerkat_runtime::DefaultPolicyTable::resolve(&persisted_input, true);
        let mut input_state =
            meerkat_runtime::InputState::new_accepted(persisted_input.header().id.clone());
        input_state.runtime_semantics = Some(
            meerkat_runtime::ingress_types::RuntimeInputSemantics::try_from_generated_admission(
                &persisted_input,
                true,
            )
            .expect("generated admission semantics"),
        );
        input_state.policy = Some(meerkat_runtime::PolicySnapshot {
            version: policy.policy_version,
            decision: policy,
        });
        input_state.persisted_input = Some(persisted_input);
        let mut seed = meerkat_runtime::input_state::InputStateSeed::new_accepted();
        seed.recovery_lane = Some(meerkat_core::types::HandlingMode::Queue);
        let active_input = meerkat_runtime::input_state::StoredInputState {
            state: input_state,
            seed,
        };
        state
            .runtime_adapter
            .register_session(target_session_id.clone())
            .await
            .expect("register session");
        state
            .runtime_adapter
            .stop_runtime_executor(&target_session_id, "seed stopped projection")
            .await
            .expect("persist conflicting stopped runtime projection");
        let active_input = {
            let mut driver = meerkat_runtime::EphemeralRuntimeDriver::new(
                meerkat_runtime::LogicalRuntimeId::new(format!(
                    "rest-persistence-record-{target_session_id}"
                )),
            );
            driver
                .recover_input_state_persistence_record(active_input)
                .expect("test input-state seed should pass generated recovery authority")
        };
        runtime_store
            .persist_input_state(
                &meerkat_runtime::LogicalRuntimeId::for_session(&target_session_id),
                &active_input,
            )
            .await
            .expect("persist conflicting active input state");

        let outcome = Box::pin(continue_session_inner(
            &state,
            &target_session_id.to_string(),
            ContinueSessionRequest {
                injected_context: None,
                transient_turn_context: None,
                session_id: target_session_id.to_string(),
                prompt: ContentInput::Text("rebuild against stopped runtime".to_string()),
                system_prompt: None,
                output_schema: None,
                structured_output_retries: None,
                reasoning_effort: None,
                keep_alive: None,
                comms_name: None,
                peer_meta: None,
                verbose: false,
                model: None,
                provider: None,
                auth_binding: None,
                max_tokens: Some(state.max_tokens.saturating_add(1)),
                hooks_override: None,
                enable_web_search: None,
                skill_refs: None,
                turn_tool_overlay: None,
                additional_instructions: None,
            },
            None,
        ))
        .await;

        assert!(
            matches!(outcome, RequestTerminal::Publish(Ok(_))),
            "rebuild should replace the stale stopped epoch and run on fresh authority: {outcome:?}"
        );
        assert!(
            state
                .session_service
                .has_live_session(&target_session_id)
                .await
                .expect("check live target session"),
            "successful rebuild should retain the recreated live session"
        );
        assert!(
            state
                .runtime_adapter
                .contains_session(&target_session_id)
                .await,
            "successful rebuild should retain its fresh runtime registration"
        );
        state
            .session_service
            .discard_live_session(&target_session_id)
            .await
            .expect("test cleanup should discard rebuilt live session");
        unregister_rest_runtime_until_terminal(&state.runtime_adapter, &target_session_id).await;
        let replacement = try_create_deferred_rest_runtime_session(&state)
            .await
            .expect("post-rebuild cleanup should release active capacity");
        assert_ne!(
            replacement, target_session_id,
            "replacement should be a separate active session admitted after cleanup"
        );
    }

    #[tokio::test]
    async fn rest_continue_rebuild_unpublished_cleanup_retries_after_active_completion() {
        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 1).await;
        state.llm_client_override = Some(Arc::new(MockLlmClient));

        let target_session_id = create_completed_rest_runtime_session(&state).await;
        state
            .session_service
            .discard_live_session(&target_session_id)
            .await
            .expect("discard live target session");
        unregister_rest_runtime_session_until_terminal_for_test(&state, &target_session_id).await;
        assert!(
            !state
                .runtime_adapter
                .contains_session(&target_session_id)
                .await,
            "test requires rebuild to prepare a new runtime registration"
        );

        let calls = Arc::new(tokio::sync::watch::channel(0).0);
        let release = Arc::new(tokio::sync::Semaphore::new(0));
        state.llm_client_override = Some(Arc::new(BlockingMockLlmClient {
            calls: Arc::clone(&calls),
            release: Arc::clone(&release),
        }));

        let executor = SurfaceRequestExecutor::new(std::time::Duration::from_millis(1));
        let ctx = executor.begin_request("rest-rebuild-unpublished-cleanup", noop_request_action());
        let request_key = ctx.key().to_string();
        let continue_state = state.clone();
        let target_for_continue = target_session_id.to_string();
        let mut continue_task = tokio::spawn(async move {
            Box::pin(continue_session_inner(
                &continue_state,
                &target_for_continue,
                ContinueSessionRequest {
                    injected_context: None,
                    transient_turn_context: None,
                    session_id: target_for_continue.clone(),
                    prompt: ContentInput::Text("complete after rebuild cleanup".to_string()),
                    system_prompt: None,
                    output_schema: None,
                    structured_output_retries: None,
                    reasoning_effort: None,
                    keep_alive: None,
                    comms_name: None,
                    peer_meta: None,
                    verbose: false,
                    model: None,
                    provider: None,
                    auth_binding: None,
                    max_tokens: Some(512),
                    hooks_override: None,
                    enable_web_search: None,
                    skill_refs: None,
                    turn_tool_overlay: None,
                    additional_instructions: None,
                },
                Some(ctx),
            ))
            .await
        });

        let mut started = calls.subscribe();
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            tokio::select! {
                reached = started.wait_for(|started| *started >= 1) => {
                    reached.expect("the blocking mock's call counter outlives the test");
                }
                result = &mut continue_task => {
                    panic!(
                        "rebuild continue completed before reaching the blocking LLM: {result:?}"
                    );
                }
            }
        })
        .await
        .expect("rebuild continue should reach the blocking LLM");
        assert!(
            state
                .runtime_adapter
                .contains_session(&target_session_id)
                .await,
            "accepted rebuild input should have a live runtime registration"
        );

        assert!(matches!(
            executor.finish_unpublished(&request_key).await,
            meerkat::surface::CompleteOutcome::Completed
        ));
        assert!(
            state
                .runtime_adapter
                .contains_session(&target_session_id)
                .await,
            "first cleanup pass should preserve the runtime while input is active"
        );

        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            loop {
                release.add_permits(1);
                tokio::select! {
                    result = &mut continue_task => break result,
                    () = tokio::time::sleep(std::time::Duration::from_millis(10)) => {}
                }
            }
        })
        .await
        .expect("rebuild continue should finish after releasing mock LLM")
        .expect("rebuild continue task should not panic");

        for _ in 0..200 {
            let runtime_registered = state
                .runtime_adapter
                .contains_session(&target_session_id)
                .await;
            let live_session = state
                .session_service
                .has_live_session(&target_session_id)
                .await
                .expect("check live target session");
            if !runtime_registered && !live_session {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        assert!(
            !state
                .runtime_adapter
                .contains_session(&target_session_id)
                .await,
            "completion-owned cleanup should retry unregister after active input drains"
        );
        assert!(
            !state
                .session_service
                .has_live_session(&target_session_id)
                .await
                .expect("check live target session"),
            "completion-owned cleanup should leave the rebuilt live session discarded"
        );
        let replacement = try_create_deferred_rest_runtime_session(&state)
            .await
            .expect("rebuild cleanup after completion should release active capacity");
        assert_ne!(
            replacement, target_session_id,
            "replacement should be admitted after completion-owned cleanup"
        );
    }

    #[cfg(feature = "comms")]
    #[tokio::test]
    async fn rest_continue_capacity_full_rejects_before_keep_alive_persist() {
        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 1).await;
        state.llm_client_override = Some(Arc::new(MockLlmClient));

        let target_session_id = create_completed_rest_runtime_comms_session(&state).await;
        let before = state
            .session_service
            .load_authoritative_session(&target_session_id)
            .await
            .expect("load target session")
            .expect("target session should exist");
        let before_metadata = before.session_metadata().expect("metadata should exist");
        assert!(
            !before_metadata.keep_alive,
            "test requires a target whose keep_alive starts disabled"
        );
        assert!(
            before_metadata.comms_name.is_some(),
            "test requires a comms-enabled target so keep_alive true is valid"
        );

        let _capacity_filler = create_deferred_rest_runtime_session(&state).await;

        let outcome = Box::pin(continue_session_inner(
            &state,
            &target_session_id.to_string(),
            ContinueSessionRequest {
                injected_context: None,
                transient_turn_context: None,
                session_id: target_session_id.to_string(),
                prompt: ContentInput::Text("must not persist keep_alive".to_string()),
                system_prompt: None,
                output_schema: None,
                structured_output_retries: None,
                reasoning_effort: None,
                keep_alive: Some(true),
                comms_name: None,
                peer_meta: None,
                verbose: false,
                model: None,
                provider: None,
                auth_binding: None,
                max_tokens: None,
                hooks_override: None,
                enable_web_search: None,
                skill_refs: None,
                turn_tool_overlay: None,
                additional_instructions: None,
            },
            None,
        ))
        .await;

        match outcome {
            RequestTerminal::RespondWithoutPublish(Err(ApiError::Conflict(message))) => {
                assert!(
                    message.contains("Max sessions"),
                    "capacity rejection should mention max sessions: {message}"
                );
            }
            other => panic!("expected capacity conflict before keep_alive persist, got {other:?}"),
        }

        let after = state
            .session_service
            .load_authoritative_session(&target_session_id)
            .await
            .expect("load target session after rejection")
            .expect("target session should still exist");
        let after_metadata = after.session_metadata().expect("metadata should exist");
        assert!(
            !after_metadata.keep_alive,
            "capacity-rejected continue must not persist keep_alive"
        );
    }

    #[cfg(feature = "mcp")]
    #[tokio::test]
    async fn rest_continue_capacity_full_rejects_before_mcp_boundary_apply() {
        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 1).await;
        state.llm_client_override = Some(Arc::new(MockLlmClient));

        let target_session_id = create_completed_rest_runtime_session(&state).await;
        let adapter = Arc::new(McpRouterAdapter::new(McpRouter::new_with_stdio_profile(
            meerkat_mcp::McpStdioLaunchProfile::trusted_host(),
        )));
        let (lifecycle_tx, lifecycle_rx) = mpsc::unbounded_channel();
        state.mcp_sessions.write().await.insert(
            target_session_id.clone(),
            SessionMcpState {
                adapter,
                turn_counter: 0,
                lifecycle_tx,
                lifecycle_rx,
                drain_task_running: Arc::new(AtomicBool::new(false)),
            },
        );
        let _capacity_filler = create_deferred_rest_runtime_session(&state).await;

        let outcome = Box::pin(continue_session_inner(
            &state,
            &target_session_id.to_string(),
            ContinueSessionRequest {
                injected_context: None,
                transient_turn_context: None,
                session_id: target_session_id.to_string(),
                prompt: ContentInput::Text("must not apply MCP boundary".to_string()),
                system_prompt: None,
                output_schema: None,
                structured_output_retries: None,
                reasoning_effort: None,
                keep_alive: None,
                comms_name: None,
                peer_meta: None,
                verbose: false,
                model: None,
                provider: None,
                auth_binding: None,
                max_tokens: None,
                hooks_override: None,
                enable_web_search: None,
                skill_refs: None,
                turn_tool_overlay: None,
                additional_instructions: None,
            },
            None,
        ))
        .await;

        match outcome {
            RequestTerminal::RespondWithoutPublish(Err(ApiError::Conflict(message))) => {
                assert!(
                    message.contains("Max sessions"),
                    "capacity rejection should mention max sessions: {message}"
                );
            }
            other => panic!("expected capacity conflict before MCP boundary, got {other:?}"),
        }

        let mcp_sessions = state.mcp_sessions.read().await;
        let mcp_state = mcp_sessions
            .get(&target_session_id)
            .expect("target MCP state should remain registered");
        assert_eq!(
            mcp_state.turn_counter, 0,
            "capacity-rejected continue must not apply the MCP boundary"
        );
    }

    #[tokio::test]
    async fn rest_peer_terminal_webhook_recovers_persisted_live_missing_session() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));

        let target_session_id = create_completed_rest_runtime_session(&state).await;
        state
            .session_service
            .discard_live_session(&target_session_id)
            .await
            .expect("discard live target session");
        unregister_rest_runtime_session_until_terminal_for_test(&state, &target_session_id).await;
        assert!(
            !state
                .session_service
                .has_live_session(&target_session_id)
                .await
                .expect("check live session"),
            "test requires a persisted-only target session"
        );
        assert!(
            !state
                .runtime_adapter
                .contains_session(&target_session_id)
                .await,
            "test requires no runtime registration so webhook admission must recreate it"
        );

        let peer_input = meerkat_runtime::peer_response_terminal_input(
            meerkat_core::comms::PeerId::new(),
            None,
            meerkat_core::PeerCorrelationId::from_uuid(uuid::Uuid::new_v4()),
            meerkat_contracts::PeerResponseTerminalStatusWire::Completed,
            json!({"target": "persisted-live-missing"}),
        );
        let admitted = admit_runtime_input_via_webhook(
            &state,
            &target_session_id,
            peer_input,
            WebhookAdmissionMode::Wakeful,
        )
        .await
        .expect("persisted-only peer terminal webhook should reserve and accept");
        assert_eq!(admitted.0, StatusCode::ACCEPTED);

        for _ in 0..200 {
            let pre_admission_cleared = state
                .runtime_pre_admissions
                .lock()
                .await
                .get(&target_session_id)
                .is_none();
            let active_inputs = state
                .runtime_adapter
                .list_active_inputs(&target_session_id)
                .await
                .unwrap_or_default();
            if pre_admission_cleared && active_inputs.is_empty() {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        panic!("persisted-only webhook input did not finish and clear pre-admission");
    }

    #[tokio::test]
    async fn rest_runtime_recovery_no_pending_releases_capacity() {
        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 1).await;
        state.llm_client_override = Some(Arc::new(MockLlmClient));

        let session_id = create_completed_rest_runtime_session(&state).await;
        state
            .session_service
            .discard_live_session(&session_id)
            .await
            .expect("discard completed live session before recovery");
        unregister_rest_runtime_until_terminal(&state.runtime_adapter, &session_id).await;

        let input_id = meerkat_core::lifecycle::InputId::new();
        let admission = state
            .session_service
            .reserve_runtime_turn_admission(&session_id)
            .await
            .expect("reserve canonical recovery admission");
        insert_rest_runtime_pre_admission(
            &state.runtime_pre_admissions,
            session_id.clone(),
            input_id.clone(),
            admission,
        )
        .await
        .expect("stage canonical recovery admission");
        let registration_lock = rest_runtime_registration_lock(&state, &session_id);
        let registration_guard = registration_lock.mutex().lock().await;
        prepare_rest_session_runtime_executor_locked(&state, &session_id, &input_id)
            .await
            .expect("canonical pre-attach recovery should rematerialize the session");
        drop(registration_guard);
        drop(registration_lock);
        let primitive =
            RunPrimitive::StagedInput(meerkat_core::lifecycle::run_primitive::StagedRunInput {
                boundary: RunApplyBoundary::Immediate,
                appends: Vec::new(),
                contributing_input_ids: vec![input_id],
                turn_metadata: Some(
                    meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                        execution_kind: Some(
                            meerkat_core::lifecycle::RuntimeExecutionKind::ResumePending,
                        ),
                        ..Default::default()
                    },
                ),
            });

        let output = super::apply_runtime_turn(
            &state.runtime_executor_context(),
            &session_id,
            meerkat_core::RunId::new(),
            &primitive,
            ContentInput::Text(String::new()),
        )
        .await
        .expect("live-missing resume-pending recovery should return no-op output");
        assert!(
            matches!(output.terminal, Some(CoreApplyTerminal::NoPendingBoundary)),
            "expected no-pending terminal from recovered completed session: {output:?}"
        );
        assert!(
            state
                .session_service
                .has_live_session(&session_id)
                .await
                .expect("check recovered live session before handoff cleanup"),
            "direct apply must retain the rebuilt live session until the exact executor is handed off"
        );
        let mut executor =
            RestSessionRuntimeExecutor::new(state.runtime_executor_context(), session_id.clone());
        meerkat_core::lifecycle::CoreExecutor::cleanup_after_runtime_stop_terminalized(
            &mut executor,
        )
        .await
        .expect("post-handoff REST executor cleanup should discard the rebuilt live session");
        assert!(
            !state
                .session_service
                .has_live_session(&session_id)
                .await
                .expect("check recovered live session"),
            "no-op recovery should discard the rematerialized live session"
        );
        assert!(
            state.runtime_adapter.contains_session(&session_id).await,
            "direct CoreExecutor apply helper must leave runtime retirement to the post-handoff machine saga"
        );

        unregister_rest_runtime_until_terminal(&state.runtime_adapter, &session_id).await;

        try_create_deferred_rest_runtime_session(&state)
            .await
            .expect("no-op recovery must release active capacity");
    }

    #[tokio::test]
    async fn rest_runtime_apply_archived_session_requests_post_handoff_teardown() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_id = create_archived_stale_rest_runtime_session(&state).await;

        let primitive = RunPrimitive::ImmediateAppend(
            meerkat_core::lifecycle::run_primitive::ConversationAppend {
                runtime_source: None,
                role: meerkat_core::lifecycle::run_primitive::ConversationAppendRole::User,
                content: CoreRenderable::Text {
                    text: "after archive".to_string(),
                },
                identity: None,
            },
        );
        let mut executor = RestSessionRuntimeExecutor {
            context: state.runtime_executor_context(),
            session_id: session_id.clone(),
            actor_witness_slot: None,
        };
        let rejected =
            CoreExecutor::apply(&mut executor, meerkat_core::RunId::new(), primitive).await;
        assert!(matches!(
            rejected,
            Err(CoreExecutorError::TeardownRequired {
                reason: meerkat_core::lifecycle::core_executor::CoreExecutorTeardownReason::ArchivedSession,
                ..
            })
        ));
        assert!(
            state.runtime_adapter.contains_session(&session_id).await,
            "archived REST apply must preserve the exact runtime registration until executor handoff"
        );
    }

    #[cfg(feature = "mcp")]
    #[tokio::test]
    async fn rest_mcp_resolver_archived_session_cleans_stale_runtime_and_adapter() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_id = create_archived_stale_rest_runtime_session(&state).await;
        let adapter = Arc::new(McpRouterAdapter::new(McpRouter::new_with_stdio_profile(
            meerkat_mcp::McpStdioLaunchProfile::trusted_host(),
        )));
        let (lifecycle_tx, lifecycle_rx) = mpsc::unbounded_channel();
        state.mcp_sessions.write().await.insert(
            session_id.clone(),
            SessionMcpState {
                adapter,
                turn_counter: 0,
                lifecycle_tx,
                lifecycle_rx,
                drain_task_running: Arc::new(AtomicBool::new(false)),
            },
        );

        let rejected = resolve_mcp_adapter(&state, &session_id).await;

        assert!(
            matches!(rejected, Err(ApiError::NotFound(_))),
            "archived REST MCP resolver should reject as not found"
        );
        assert!(
            !state.runtime_adapter.contains_session(&session_id).await,
            "archived REST MCP resolver should unregister stale runtime state"
        );
        assert!(
            !state.mcp_sessions.read().await.contains_key(&session_id),
            "archived REST MCP resolver should remove stale live MCP adapter"
        );
    }

    #[tokio::test]
    async fn rest_runtime_recovery_rejects_archived_session_before_binding() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let created = state
            .session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(&state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("deferred session create should succeed");
        let session_id = created.session_id;
        state
            .session_service
            .archive_with_machine_protocol(
                &session_id,
                MachineSessionArchiveProtocol::from_machine(state.runtime_adapter.as_ref()),
            )
            .await
            .expect("archive should retire through machine authority");
        unregister_rest_runtime_until_terminal(&state.runtime_adapter, &session_id).await;
        assert!(
            !state.runtime_adapter.contains_session(&session_id).await,
            "test must remove the archived runtime registration before recovery"
        );

        let primitive =
            RunPrimitive::StagedInput(meerkat_core::lifecycle::run_primitive::StagedRunInput {
                boundary: RunApplyBoundary::Immediate,
                appends: Vec::new(),
                contributing_input_ids: vec![meerkat_core::lifecycle::InputId::new()],
                turn_metadata: Some(
                    meerkat_core::lifecycle::run_primitive::RuntimeTurnMetadata {
                        execution_kind: Some(
                            meerkat_core::lifecycle::RuntimeExecutionKind::ContentTurn,
                        ),
                        ..Default::default()
                    },
                ),
            });

        let rejected = super::apply_runtime_turn(
            &state.runtime_executor_context(),
            &session_id,
            meerkat_core::RunId::new(),
            &primitive,
            ContentInput::Text("archived".to_string()),
        )
        .await;
        assert!(
            matches!(rejected, Err(SessionError::NotFound { .. })),
            "archived runtime recovery should reject before materialization: {rejected:?}"
        );
        assert!(
            !state.runtime_adapter.contains_session(&session_id).await,
            "archived runtime recovery must not leave a runtime registration"
        );
    }

    #[tokio::test]
    async fn test_app_state_default() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        assert!(!resolved_default_model(&state).await.is_empty());
        assert!(state.max_tokens > 0);
        assert_eq!(state.user_config_root, Some(temp.path().join("user")));
        assert!(
            !effective_config_for_state(&state)
                .await
                .unwrap()
                .model_fallback
                .is_enabled()
        );
        // runtime_adapter is always present (non-optional)
    }

    /// A pre-0.8.37 `[model_fallback] enabled = true` document (no chain)
    /// loads with fallback disabled instead of refusing startup, and loading
    /// never rewrites it. Writes stay strict
    /// (`config_writes_reject_enabled_fallback_without_chain`).
    #[tokio::test]
    async fn explicit_user_config_root_loads_legacy_fallback_default_disabled() {
        let temp = TempDir::new().unwrap();
        let user_root = temp.path().join("user");
        let config_dir = user_root.join(".rkat");
        tokio::fs::create_dir_all(&config_dir).await.unwrap();
        let config_path = config_dir.join("config.toml");
        let invalid = "[model_fallback]\nenabled = true\n";
        tokio::fs::write(&config_path, invalid).await.unwrap();
        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.selection = RealmSelection::Explicit {
            realm_id: meerkat_core::RealmId::global().to_string(),
        };
        bootstrap.realm.state_root = Some(temp.path().join("realms"));
        bootstrap.context.context_root = Some(temp.path().to_path_buf());
        bootstrap.context.user_config_root = Some(user_root);

        let state = AppState::load_from_with_bootstrap(
            temp.path().to_path_buf(),
            bootstrap,
            false,
            test_credential_store(temp.path()),
        )
        .await
        .expect("legacy fallback default must not refuse startup");
        assert!(
            !effective_config_for_state(&state)
                .await
                .unwrap()
                .model_fallback
                .is_enabled()
        );
        assert_eq!(
            tokio::fs::read_to_string(&config_path).await.unwrap(),
            invalid
        );

        // Read-modify-write over the legacy head doc succeeds (the load half
        // normalized it) and persists the no-policy form (fallback off here,
        // since nothing is inherited).
        let Json(after_patch) = patch_config(
            State(state),
            Json(PatchConfigRequest::Wrapped {
                patch: serde_json::json!({"max_tokens": 3072}),
                expected_generation: None,
            }),
        )
        .await
        .expect("patch over a legacy head doc");
        assert_eq!(after_patch.config.max_tokens, Some(3072));
        assert_eq!(after_patch.config.model_fallback.enabled, None);
        assert!(!after_patch.config.model_fallback.is_enabled());
    }

    /// Following the legacy warning's advice through the REST patch API: a
    /// delta that adds a chain merges onto the PERSISTED head doc, so fallback
    /// stays on (the preview validates exactly what the store commits).
    #[tokio::test]
    async fn patch_adding_chain_to_legacy_fallback_default_keeps_fallback_enabled() {
        let temp = TempDir::new().unwrap();
        let user_root = temp.path().join("user");
        let config_dir = user_root.join(".rkat");
        tokio::fs::create_dir_all(&config_dir).await.unwrap();
        let config_path = config_dir.join("config.toml");
        tokio::fs::write(&config_path, "[model_fallback]\nenabled = true\n")
            .await
            .unwrap();
        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.selection = RealmSelection::Explicit {
            realm_id: meerkat_core::RealmId::global().to_string(),
        };
        bootstrap.realm.state_root = Some(temp.path().join("realms"));
        bootstrap.context.context_root = Some(temp.path().to_path_buf());
        bootstrap.context.user_config_root = Some(user_root);
        let state = AppState::load_from_with_bootstrap(
            temp.path().to_path_buf(),
            bootstrap,
            false,
            test_credential_store(temp.path()),
        )
        .await
        .expect("legacy fallback default must not refuse startup");

        let Json(after_patch) = patch_config(
            State(state),
            Json(PatchConfigRequest::Wrapped {
                patch: serde_json::json!({
                    "model_fallback": {
                        "chain": [{ "model": "gpt-5.5", "provider": "openai" }]
                    }
                }),
                expected_generation: None,
            }),
        )
        .await
        .expect("adding a chain to a legacy head doc");
        assert_eq!(after_patch.config.model_fallback.enabled, Some(true));
        assert_eq!(after_patch.config.model_fallback.chain.len(), 1);
        let (persisted, warnings) =
            meerkat_core::FileConfigStore::new(config_path, meerkat_models::canonical())
                .get_with_warnings()
                .await
                .unwrap();
        assert!(persisted.model_fallback.is_enabled());
        assert_eq!(persisted.model_fallback.chain.len(), 1);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    /// Writes stay strict: a config write that introduces
    /// `model_fallback.enabled = true` with an empty chain is refused.
    #[tokio::test]
    async fn config_writes_reject_enabled_fallback_without_chain() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();

        let patch_err = patch_config(
            State(state),
            Json(PatchConfigRequest::Wrapped {
                patch: serde_json::json!({"model_fallback": {"enabled": true}}),
                expected_generation: None,
            }),
        )
        .await
        .expect_err("patch must reject enabled fallback without a chain");
        match patch_err {
            ApiError::BadRequest(message) => assert!(
                message
                    .contains("model_fallback.enabled = true requires a nonempty explicit chain"),
                "{message}"
            ),
            other => panic!("expected BadRequest, got {other:?}"),
        }
    }

    /// Regression (default-model ladder): with `config.agent.model` EMPTY the
    /// create-session default must resolve through the canonical
    /// `meerkat::resolve_create_session_default_model` ladder (per-provider
    /// defaults → catalog global default), never collapse to `""` the way the
    /// deleted `AppState.default_model` snapshot of `config.agent.model` did.
    #[tokio::test]
    async fn create_session_default_model_resolves_ladder_when_agent_model_empty() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let mut config = state
            .config_runtime
            .get()
            .await
            .expect("config should read")
            .config;
        config.agent.model = String::new();
        state
            .config_runtime
            .set(config.clone(), None)
            .await
            .expect("config should persist");

        let resolved = resolve_default_model(&state)
            .await
            .expect("default model must resolve");
        assert!(
            !resolved.is_empty(),
            "empty config.agent.model must resolve the catalog ladder, not ''"
        );
        assert_eq!(
            resolved,
            meerkat::resolve_create_session_default_model(&config),
            "REST must serve exactly the canonical ladder over the current config"
        );
    }

    fn rest_inherited_gemini_binding() -> (Config, meerkat_core::AuthBindingRef) {
        let mut config = Config::default();
        let mut global = meerkat_core::RealmConfigSection::default();
        global.backend.insert(
            "google".to_string(),
            meerkat_core::BackendProfileConfig {
                provider: "gemini".to_string(),
                backend_kind: "google_code_assist".to_string(),
                base_url: None,
                options: serde_json::Value::Null,
                server: None,
            },
        );
        global.auth.insert(
            "oauth".to_string(),
            meerkat_core::AuthProfileConfig {
                provider: "gemini".to_string(),
                auth_method: "google_oauth".to_string(),
                source: meerkat_core::CredentialSourceSpec::ManagedStore,
                constraints: Default::default(),
                metadata_defaults: Default::default(),
            },
        );
        global.binding.insert(
            "primary".to_string(),
            meerkat_core::ProviderBindingConfig {
                backend_profile: "google".to_string(),
                auth_profile: "oauth".to_string(),
                credential_account: None,
                default_model: Some("gemini-3.1-flash-lite-preview".to_string()),
                policy: Default::default(),
                provider_default: true,
            },
        );
        config.realm.insert("global".to_string(), global);
        config.realm.insert(
            "dev".to_string(),
            meerkat_core::RealmConfigSection {
                parent: Some(meerkat_core::RealmId::global()),
                ..Default::default()
            },
        );
        let binding = meerkat_core::AuthBindingRef {
            realm: meerkat_core::RealmId::parse("dev").expect("realm"),
            binding: meerkat_core::BindingId::parse("primary").expect("binding"),
            profile: None,
            origin: meerkat_core::BindingOrigin::Configured,
        };
        (config, binding)
    }

    #[test]
    fn rest_create_session_resolution_preserves_supported_config_pin() {
        let mut config = Config::default();
        config.agent.model = "claude-opus-4-7".to_string();
        config.models.anthropic = "claude-sonnet-4-6".to_string();

        let resolved = resolve_rest_create_session_model(&config, None, None, None)
            .expect("REST lowers through shared resolver");
        assert_eq!(resolved.model, "claude-opus-4-7");
        assert_eq!(resolved.provider, Provider::Anthropic);
    }

    #[test]
    fn rest_create_session_resolution_preserves_inherited_binding_owner() {
        let (config, binding) = rest_inherited_gemini_binding();
        let resolved = resolve_rest_create_session_model(&config, None, None, Some(binding))
            .expect("REST resolves inherited binding");

        assert_eq!(resolved.model, "gemini-3.1-flash-lite-preview");
        assert_eq!(resolved.provider, Provider::Gemini);
        assert_eq!(
            resolved
                .auth_binding
                .expect("owner-stamped binding")
                .realm
                .as_str(),
            "global"
        );
    }

    #[test]
    fn rest_create_session_resolution_rejects_explicit_model_binding_mismatch() {
        let (config, binding) = rest_inherited_gemini_binding();
        let err = resolve_rest_create_session_model(
            &config,
            Some("gpt-5.5".to_string()),
            None,
            Some(binding),
        )
        .expect_err("known model owner must match binding provider");

        assert!(err.to_string().contains("registered for provider 'openai'"));
    }

    #[test]
    fn rest_create_session_resolution_preserves_config_fault_ownership() {
        let config_error = meerkat::CreateSessionModelResolutionError::Config(
            meerkat_core::ConfigError::Validation("broken model registry".to_string()),
        );
        assert!(matches!(
            create_session_model_resolution_error_to_api(config_error),
            ApiError::Configuration(_)
        ));
        let binding_error =
            meerkat::CreateSessionModelResolutionError::BindingMissingProviderDefault {
                realm: meerkat_core::RealmId::parse("dev").expect("realm"),
                binding: meerkat_core::BindingId::parse("primary").expect("binding"),
                provider: meerkat_core::Provider::SelfHosted,
            };
        assert!(matches!(
            create_session_model_resolution_error_to_api(binding_error),
            ApiError::Configuration(_)
        ));

        assert!(matches!(
            create_session_model_resolution_error_to_api(
                meerkat::CreateSessionModelResolutionError::EmptyExplicitModel,
            ),
            ApiError::BadRequest(_)
        ));
        assert!(matches!(
            create_session_model_resolution_error_to_api(
                meerkat::CreateSessionModelResolutionError::MissingProviderDefault {
                    provider: meerkat_core::Provider::SelfHosted,
                },
            ),
            ApiError::BadRequest(_)
        ));
    }

    #[tokio::test]
    async fn validate_prompt_video_input_accepts_self_hosted_alias_from_runtime_registry() {
        let config = self_hosted_test_config(true);

        let identity = resolve_validation_identity(&config, "gemma-4-e2b", None)
            .expect("self-hosted alias should resolve");
        assert_eq!(identity.provider, Provider::SelfHosted);

        validate_prompt_video_input(&config, &inline_video_prompt(), &identity)
            .expect("self-hosted aliases should validate inline video against the active registry");
    }

    #[tokio::test]
    async fn validate_prompt_video_input_rejects_inline_video_for_wrong_provider_known_model() {
        let config = Config::default();
        let identity = validation_identity(Provider::Anthropic, "gemini-3.5-flash");

        let err = validate_prompt_video_input(&config, &inline_video_prompt(), &identity)
            .expect_err("wrong typed provider must not inherit Gemini inline-video support");

        let evidence = err
            .unsupported_evidence()
            .expect("unsupported inline-video error should carry typed evidence");
        assert_eq!(
            evidence.capability,
            meerkat_core::ModelCapability::InlineVideo
        );
        assert_eq!(
            evidence.reason,
            meerkat_core::UnsupportedModelCapabilityReason::ProviderModelProfileMissing
        );
        assert_eq!(evidence.provider, Provider::Anthropic);
        assert_eq!(evidence.model, "gemini-3.5-flash");
    }

    #[tokio::test]
    async fn validate_prompt_video_input_rejects_inline_video_for_unknown_provider_model_pair() {
        let config = Config::default();
        let identity = validation_identity(Provider::Other, "uncatalogued-video-model");

        let err = validate_prompt_video_input(&config, &inline_video_prompt(), &identity)
            .expect_err("unknown provider/model pair must fail closed without defaults");

        let evidence = err
            .unsupported_evidence()
            .expect("unknown provider/model must carry typed unsupported evidence");
        assert_eq!(
            evidence.reason,
            meerkat_core::UnsupportedModelCapabilityReason::ProviderModelProfileMissing
        );
        assert_eq!(evidence.provider, Provider::Other);
        assert_eq!(evidence.model, "uncatalogued-video-model");
    }

    #[tokio::test]
    async fn validate_prompt_video_input_rejects_inline_video_without_typed_provider_authority() {
        let config = Config::default();
        let identity = validation_identity(Provider::Other, "gemini-3.5-flash");

        let err = validate_prompt_video_input(&config, &inline_video_prompt(), &identity)
            .expect_err(
                "known model/display strings must not select capability without typed provider",
            );

        let evidence = err
            .unsupported_evidence()
            .expect("providerless display/model strings must carry typed unsupported evidence");
        assert_eq!(
            evidence.reason,
            meerkat_core::UnsupportedModelCapabilityReason::ProviderModelProfileMissing
        );
        assert_eq!(evidence.provider, Provider::Other);
        assert_eq!(evidence.model, "gemini-3.5-flash");
    }

    #[tokio::test]
    async fn validation_identity_rejects_explicit_provider_that_contradicts_catalog_owner() {
        let config = Config::default();

        let err = resolve_validation_identity(&config, "gpt-5.4", Some(Provider::Anthropic))
            .expect_err("validation identity should fail closed for wrong-provider overrides");

        assert!(
            err.contains("registered for provider 'openai'")
                && err.contains("not provider 'anthropic'")
                && err.contains("gpt-5.4"),
            "error should identify the rejected provider/model pair: {err}"
        );
    }

    #[tokio::test]
    async fn validation_identity_rejects_uncatalogued_model_without_provider_authority() {
        let config = Config::default();

        let err = resolve_validation_identity(&config, "unknown-model", None)
            .expect_err("validation identity should fail closed without a typed provider owner");

        assert!(
            err.contains("requires an explicit provider or a registered model owner")
                && err.contains("unknown-model"),
            "error should identify the missing provider authority: {err}"
        );
    }

    #[test]
    fn test_error_response_serialization() {
        let err = ErrorResponse {
            error: "test error".to_string(),
            code: "TEST_ERROR".to_string(),
            details: None,
        };
        let json = serde_json::to_string(&err).unwrap();
        assert!(json.contains("test error"));
        assert!(json.contains("TEST_ERROR"));
    }

    #[cfg(feature = "comms")]
    #[test]
    fn test_normalize_rest_comms_send_error_includes_structured_details() {
        let err = normalize_rest_comms_send_error(
            Some("peer-a"),
            &meerkat_core::comms::SendError::PeerOffline,
        );
        match err {
            ApiError::InternalWithData {
                message,
                code,
                details,
            } => {
                assert!(message.starts_with("peer_unreachable:"));
                assert_eq!(code, "peer_unreachable");
                assert_eq!(details.get("peer").and_then(Value::as_str), Some("peer-a"));
                assert_eq!(
                    details.get("reason").and_then(Value::as_str),
                    Some("offline_or_no_ack")
                );
            }
            other => panic!("expected structured internal error, got {other:?}"),
        }
    }

    #[cfg(feature = "comms")]
    #[test]
    fn test_normalize_rest_comms_send_error_fallback_is_structured() {
        let err = normalize_rest_comms_send_error(
            Some("peer-a"),
            &meerkat_core::comms::SendError::Internal("boom".to_string()),
        );
        match err {
            ApiError::InternalWithData {
                message,
                code,
                details,
            } => {
                assert_eq!(message, "send_failed: internal: boom");
                assert_eq!(code, "send_failed");
                assert_eq!(
                    details.get("code").and_then(Value::as_str),
                    Some("send_failed")
                );
                assert_eq!(
                    details.get("message").and_then(Value::as_str),
                    Some("internal: boom")
                );
            }
            other => panic!("expected structured internal error, got {other:?}"),
        }
    }

    #[cfg(feature = "comms")]
    #[test]
    fn test_normalize_rest_comms_send_error_response_to_a_non_requester_is_send_failed() {
        let addressee = meerkat_core::comms::PeerId::new();
        let in_reply_to = meerkat_core::interaction::InteractionId(uuid::Uuid::new_v4());
        let err = normalize_rest_comms_send_error(
            Some("peer-a"),
            &meerkat_core::comms::SendError::ResponseAddresseeNotRequester {
                in_reply_to,
                addressee,
            },
        );
        let named = [addressee.to_string(), in_reply_to.to_string()];
        match err {
            ApiError::InternalWithData {
                message,
                code,
                details,
            } => {
                assert_eq!(code, "send_failed");
                assert!(message.starts_with("send_failed: "), "{message}");
                assert_eq!(
                    details.get("code").and_then(Value::as_str),
                    Some("send_failed")
                );
                let detail = details
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                for name in &named {
                    assert!(message.contains(name.as_str()), "{message}");
                    assert!(detail.contains(name.as_str()), "{detail}");
                }
            }
            other => panic!("expected structured send_failed, got {other:?}"),
        }
    }

    #[cfg(feature = "comms")]
    #[test]
    fn test_normalize_rest_comms_send_error_transport_maps_to_peer_unreachable() {
        let err = normalize_rest_comms_send_error(
            Some("peer-a"),
            &meerkat_core::comms::SendError::Transport(
                "Transport error: connection refused".into(),
            ),
        );
        match err {
            ApiError::InternalWithData {
                message,
                code,
                details,
            } => {
                assert!(message.starts_with("peer_unreachable:"));
                assert_eq!(code, "peer_unreachable");
                assert_eq!(details.get("peer").and_then(Value::as_str), Some("peer-a"));
                assert_eq!(
                    details.get("reason").and_then(Value::as_str),
                    Some("transport_error")
                );
                assert_eq!(
                    details.get("details").and_then(Value::as_str),
                    Some("Transport error: connection refused")
                );
            }
            other => panic!("expected structured internal error, got {other:?}"),
        }
    }

    #[cfg(feature = "comms")]
    #[test]
    fn test_normalize_rest_comms_send_error_preserves_admission_drop_reason() {
        let err = normalize_rest_comms_send_error(
            Some("peer-a"),
            &meerkat_core::comms::SendError::AdmissionDropped {
                reason: meerkat_core::comms::AdmissionDropReason::UntrustedSender,
            },
        );
        match err {
            ApiError::InternalWithData {
                message,
                code,
                details,
            } => {
                assert!(message.starts_with("peer_admission_dropped:"));
                assert_eq!(code, "peer_admission_dropped");
                assert_eq!(details.get("peer").and_then(Value::as_str), Some("peer-a"));
                assert_eq!(
                    details.get("reason").and_then(Value::as_str),
                    Some("untrusted_sender")
                );
            }
            other => panic!("expected structured internal error, got {other:?}"),
        }
    }

    #[cfg(feature = "comms")]
    #[test]
    fn test_normalize_rest_comms_send_error_preserves_durable_rejection_identity() {
        let envelope_id = uuid::Uuid::new_v4();
        let err = normalize_rest_comms_send_error(
            Some("peer-a"),
            &meerkat_core::comms::SendError::DurableAdmissionRejected { envelope_id },
        );
        match err {
            ApiError::InternalWithData {
                message,
                code,
                details,
            } => {
                assert!(message.starts_with("peer_input_rejected:"));
                assert_eq!(code, "peer_input_rejected");
                assert_eq!(details["code"], "peer_input_rejected");
                assert_eq!(details["peer"], "peer-a");
                assert_eq!(details["envelope_id"], envelope_id.to_string());
            }
            other => panic!("expected structured internal error, got {other:?}"),
        }
    }

    // REST's `send_ambiguous` payload, byte for byte. RPC and MCP build it from
    // the same `CommsSendErrorData::ambiguous_delivery` constructor.
    #[cfg(feature = "comms")]
    #[test]
    fn test_normalize_rest_comms_send_error_names_ambiguous_delivery() {
        let envelope_id = uuid::Uuid::new_v4();
        let err = normalize_rest_comms_send_error(
            Some("peer-a"),
            &meerkat_core::comms::SendError::AmbiguousDelivery {
                envelope_id,
                detail: "ack timed out".to_string(),
            },
        );
        let expected_message = format!(
            "delivery outcome for envelope {envelope_id} is unknown; it may already be \
             delivered. Reconcile against durable work truth before any new attempt - a \
             retry can duplicate. (ack timed out)"
        );
        match err {
            ApiError::InternalWithData {
                message,
                code,
                details,
            } => {
                assert_eq!(code, "send_ambiguous");
                assert_eq!(message, format!("send_ambiguous: {expected_message}"));
                assert_eq!(
                    details,
                    json!({
                        "code": "send_ambiguous",
                        "message": expected_message,
                        "envelope_id": envelope_id.to_string(),
                        "retry_safe": false,
                        "required_action": "reconcile",
                    })
                );
            }
            other => panic!("expected structured internal error, got {other:?}"),
        }
    }

    #[cfg(feature = "comms")]
    #[test]
    fn test_rest_comms_send_result_uses_contract_peer_request_projection() {
        let envelope_id = uuid::Uuid::new_v4();
        let interaction_id = meerkat_core::interaction::InteractionId(uuid::Uuid::new_v4());

        let payload = serde_json::to_value(CommsSendResult::from(
            meerkat_core::comms::SendReceipt::PeerRequestSent {
                envelope_id,
                interaction_id,
                stream_reserved: true,
                delivery: meerkat_core::comms::PeerDeliveryOutcome::Queued,
            },
        ))
        .unwrap();

        assert_eq!(
            payload["request_id"],
            serde_json::json!(envelope_id.to_string())
        );
        assert_eq!(
            payload["interaction_id"],
            serde_json::json!(interaction_id.0.to_string())
        );
        assert_eq!(payload["delivery"], serde_json::json!("queued"));
    }

    #[cfg(feature = "comms")]
    #[test]
    fn test_comms_peers_payload_uses_typed_core_wire_contract() {
        let payload = comms_peers_payload(vec![sample_peer_directory_entry()]);

        assert_peer_directory_wire(&payload);
    }

    #[cfg(feature = "comms")]
    fn sample_peer_directory_entry() -> meerkat_core::comms::PeerDirectoryEntry {
        meerkat_core::comms::PeerDirectoryEntry {
            peer_id: meerkat_core::comms::PeerId::new(),
            name: meerkat_core::comms::PeerName::new("agent").unwrap(),
            address: meerkat_core::comms::PeerAddress::new(
                meerkat_core::comms::PeerTransport::Inproc,
                "agent",
            ),
            source: meerkat_core::comms::PeerDirectorySource::Inproc,
            sendable_kinds: vec![
                meerkat_core::comms::PeerSendability::PeerMessage,
                meerkat_core::comms::PeerSendability::PeerRequest,
            ],
            capabilities: meerkat_core::comms::PeerCapabilitySet::default()
                .with_extension("vendor.echo", serde_json::json!({ "enabled": true })),
            meta: meerkat_core::PeerMeta::default(),
        }
    }

    #[cfg(feature = "comms")]
    fn assert_peer_directory_wire(result: &Value) {
        let peer = &result["peers"][0];

        assert_eq!(peer["source"], "inproc");
        assert_eq!(
            peer["sendable_kinds"],
            serde_json::json!(["peer_message", "peer_request"])
        );
        assert_eq!(peer["capabilities"]["version"], 1);
        assert_eq!(
            peer["capabilities"]["extensions"]["vendor.echo"]["enabled"],
            true
        );
    }

    #[tokio::test]
    async fn test_app_state_builtins_disabled_by_default() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        assert!(!state.enable_builtins);
        assert!(!state.enable_shell);
    }

    /// On the REST host a session's schedule whose target is a session
    /// created on demand is refused unless the dispatch carries the host's
    /// own statements about that session, which a turn dispatched here
    /// carries none of: by a create and by an update of one the host wrote.
    /// Nothing is written for it. The host's own call, of no session's turn,
    /// writes one as before.
    #[tokio::test]
    async fn a_sessions_schedule_that_creates_a_session_is_refused_on_the_rest_host() {
        use meerkat_core::AgentToolDispatcher as _;

        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let tools = ScheduleToolDispatcher::new(state.schedule_service.clone());
        let writer = meerkat_core::ToolDispatchContext::default()
            .with_runtime_identity(SessionId::new(), None);
        let fresh = json!({
            "name": "a fresh session",
            "trigger": {
                "type": "once",
                "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
            },
            "target": {
                "target_kind": "session",
                "type": "materialize_on_demand_session",
                "create": { "model": "gpt-5.4" },
                "action": { "type": "prompt", "prompt": "Run the report." }
            }
        });
        let raw =
            |args: &Value| serde_json::value::RawValue::from_string(args.to_string()).unwrap();
        let refused_session_creation =
            |answer: &Result<meerkat_core::ToolDispatchOutcome, meerkat_core::ToolError>| {
                matches!(
                    answer,
                    Err(meerkat_core::ToolError::PolicyDenied { denial })
                        if denial.code == "schedule_session_creation_not_allowed"
                )
            };

        let args = raw(&fresh);
        let created = tools
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "a-sessions-write",
                    name: "meerkat_schedule_create",
                    args: &args,
                },
                &writer,
            )
            .await;
        assert!(
            refused_session_creation(&created),
            "a session's schedule that creates a session is refused: {created:?}"
        );
        assert!(
            state.schedule_service.list().await.unwrap().is_empty(),
            "nothing is stored"
        );

        let hosts = tools
            .dispatch(meerkat_core::types::ToolCallView {
                id: "the-hosts-write",
                name: "meerkat_schedule_create",
                args: &args,
            })
            .await
            .expect("the host's own call writes one");
        let hosts: Value = serde_json::from_str(&hosts.result.text_content()).unwrap();
        let stored = state.schedule_service.list().await.unwrap();
        assert_eq!(stored.len(), 1);
        let args = raw(&json!({ "schedule_id": hosts["schedule_id"], "name": "renamed" }));
        let updated = tools
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "a-sessions-write",
                    name: "meerkat_schedule_update",
                    args: &args,
                },
                &writer,
            )
            .await;
        assert!(
            refused_session_creation(&updated),
            "a session's update of a schedule that creates a session is refused: {updated:?}"
        );
        assert_eq!(
            state.schedule_service.list().await.unwrap(),
            stored,
            "the schedule is as it was"
        );
    }

    /// A model whose first request calls `meerkat_schedule_create` for a
    /// schedule whose target is a session created on demand, and whose later
    /// requests answer text.
    struct SessionSchedulingLlmClient {
        calls: AtomicUsize,
    }

    #[async_trait]
    impl LlmClient for SessionSchedulingLlmClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a LlmRequest,
        ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
            let usage = || {
                Ok(LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        provider_for_successful_rest_test_model(&request.model),
                        &request.model,
                        meerkat_core::Usage::default(),
                    ),
                })
            };
            let events = if self.calls.fetch_add(1, AtomicOrdering::SeqCst) == 0 {
                vec![
                    Ok(LlmEvent::ToolCallComplete {
                        id: "make-a-fresh-session-schedule".into(),
                        name: "meerkat_schedule_create".into(),
                        args: json!({
                            "name": "a fresh session",
                            "trigger": {
                                "type": "once",
                                "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
                            },
                            "target": {
                                "target_kind": "session",
                                "type": "materialize_on_demand_session",
                                "create": { "model": "gpt-5.4" },
                                "action": { "type": "prompt", "prompt": "Run the report." }
                            }
                        }),
                        meta: None,
                    }),
                    usage(),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
                    }),
                ]
            } else {
                vec![
                    Ok(LlmEvent::TextDelta {
                        delta: "ok".to_string(),
                        meta: None,
                    }),
                    usage(),
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                    }),
                ]
            };
            Box::pin(stream::iter(events))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// A model that calls the tool its prompt names: a last user message
    /// holding `CALL <tool> <json arguments>` is answered with that tool
    /// call, every other request with the text "ok". It keeps no state, so
    /// it serves a host loaded again over the same directory alike.
    struct CallScriptLlmClient;

    #[async_trait]
    impl LlmClient for CallScriptLlmClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a LlmRequest,
        ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
            let usage = Ok(LlmEvent::UsageUpdate {
                usage: meerkat_core::TurnUsage::host_declared(
                    provider_for_successful_rest_test_model(&request.model),
                    &request.model,
                    meerkat_core::Usage::default(),
                ),
            });
            let asked = match request.messages.last() {
                Some(meerkat_core::Message::User(user)) => {
                    let text = user.text_content();
                    text.find("CALL ").and_then(|at| {
                        let (name, arguments) = text[at + "CALL ".len()..].split_once(' ')?;
                        let arguments = serde_json::Deserializer::from_str(arguments)
                            .into_iter::<Value>()
                            .next()?
                            .ok()?;
                        Some((name.to_string(), arguments))
                    })
                }
                _ => None,
            };
            let events = match asked {
                Some((name, args)) => vec![
                    Ok(LlmEvent::ToolCallComplete {
                        id: format!("call_{name}"),
                        name,
                        args,
                        meta: None,
                    }),
                    usage,
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::ToolUse),
                    }),
                ],
                None => vec![
                    Ok(LlmEvent::TextDelta {
                        delta: "ok".to_string(),
                        meta: None,
                    }),
                    usage,
                    Ok(LlmEvent::Done {
                        outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                    }),
                ],
            };
            Box::pin(stream::iter(events))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// A REST host over `root`, in a realm whose configuration gives the
    /// reserved `global` realm two OpenAI bindings: `main`, which it selects
    /// by default, and `second`. The key's source names a variable nothing
    /// sets: the scripted model resolves no credential.
    async fn rest_host_with_a_default_binding(root: &std::path::Path) -> AppState {
        let realm_id = "rest-default-binding-test";
        let realms_root = root.join("realms");
        let realm_root = realms_root.join(realm_id);
        tokio::fs::create_dir_all(&realm_root).await.unwrap();
        tokio::fs::write(
            realm_root.join("config.toml"),
            r#"
[realm.global]
default_binding = "main"

[realm.global.backend.openai_primary]
provider = "openai"
backend_kind = "openai_api"

[realm.global.auth.openai_key]
provider = "openai"
auth_method = "api_key"
source = { kind = "env", env = "SCHEDULE_ROW_KEY_NOT_SET" }

[realm.global.binding.main]
backend_profile = "openai_primary"
auth_profile = "openai_key"

[realm.global.binding.second]
backend_profile = "openai_primary"
auth_profile = "openai_key"
"#,
        )
        .await
        .unwrap();
        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.state_root = Some(realms_root);
        bootstrap.realm.selection = meerkat_core::RealmSelection::Explicit {
            realm_id: realm_id.to_string(),
        };
        bootstrap.context.context_root = Some(root.to_path_buf());
        bootstrap.context.user_config_root = Some(root.join("user"));
        let mut state = AppState::load_from_with_bootstrap(
            root.to_path_buf(),
            bootstrap,
            false,
            test_credential_store(root),
        )
        .await
        .expect("the host loads");
        state.llm_client_override = Some(Arc::new(CallScriptLlmClient));
        state
    }

    /// One `POST` with a JSON body on `app`: the status and the JSON answer.
    async fn rest_post(app: &Router, uri: &str, body: Value) -> (StatusCode, Value) {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let response = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            app.clone().oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            ),
        )
        .await
        .expect("the route answers")
        .unwrap();
        let status = response.status();
        let answer = response.into_body().collect().await.unwrap().to_bytes();
        (
            status,
            serde_json::from_slice(&answer).unwrap_or(Value::Null),
        )
    }

    /// A session on the binding the host selects by default stays a default
    /// writer across a restart of the host. Its first life writes a schedule
    /// that creates a session; the host is loaded again over the same
    /// directory, the session is rebuilt from its stored record, which
    /// carries that binding, and its change of the schedule is taken as
    /// before. The binding is named in the first request, since a scripted
    /// model resolves no credential: the stored record is the one a
    /// credential resolution leaves. A session that names a binding the
    /// host does not select by default is refused, and nothing is stored.
    #[tokio::test]
    async fn a_rest_session_on_the_hosts_default_binding_schedules_a_session_across_a_restart() {
        let fresh = |name: &str| {
            format!(
                "CALL meerkat_schedule_create {}",
                json!({
                    "name": name,
                    "trigger": {
                        "type": "once",
                        "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
                    },
                    "target": {
                        "target_kind": "session",
                        "type": "materialize_on_demand_session",
                        "create": { "model": "gpt-5.4" },
                        "action": { "type": "prompt", "prompt": "Run the report." }
                    }
                })
            )
        };
        let on = |binding: &str| json!({ "realm": "global", "binding": binding });

        let temp = TempDir::new().unwrap();
        let first = rest_host_with_a_default_binding(temp.path()).await;
        let schedules = first.schedule_service.clone();
        let app = router(first.clone());
        let (status, created) = rest_post(
            &app,
            "/sessions",
            json!({ "prompt": fresh("first life"), "model": "gpt-5.4", "auth_binding": on("main") }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let stored = schedules.list().await.unwrap();
        assert_eq!(
            stored.len(),
            1,
            "a session on the host's default binding schedules a session: {created}"
        );
        let session_id = created["session_id"].as_str().expect("the session's id");
        let schedule_id = stored[0].schedule_id.to_string();
        drop(app);
        first.shutdown_schedule_host().await;
        unregister_runtime_sessions_for_shutdown(&first).await;
        drop(first);

        let second = rest_host_with_a_default_binding(temp.path()).await;
        let (status, continued) = rest_post(
            &router(second.clone()),
            &format!("/sessions/{session_id}/messages"),
            json!({
                "session_id": session_id,
                "prompt": format!(
                    "CALL meerkat_schedule_update {}",
                    json!({ "schedule_id": schedule_id, "name": "after the restart" })
                ),
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{continued}");
        let stored = second.schedule_service.list().await.unwrap();
        assert_eq!(
            stored
                .iter()
                .map(|schedule| schedule.config.name.as_deref())
                .collect::<Vec<_>>(),
            [Some("after the restart")],
            "the session rebuilt from storage changes its schedule as before"
        );

        let other = TempDir::new().unwrap();
        let host = rest_host_with_a_default_binding(other.path()).await;
        let (status, named) = rest_post(
            &router(host.clone()),
            "/sessions",
            json!({ "prompt": fresh("a binding of its own"), "model": "gpt-5.4", "auth_binding": on("second") }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{named}");
        let stored = host.schedule_service.list().await.unwrap();
        assert!(
            stored.is_empty(),
            "a session that names a binding of its own schedules no session: {stored:?}"
        );
    }

    /// Through REST's own door, in process: a host loaded from a realm
    /// whose configuration is `host_config` takes `POST /sessions` with
    /// `create` as the request's members beside the prompt, and the
    /// session's model writes a schedule that creates a session in that
    /// first turn. Returns the schedules the host holds afterwards, with
    /// the host's router and the directory it lives in.
    async fn schedules_after_a_rest_session_schedules_a_session(
        host_config: &str,
        create: Value,
    ) -> (Vec<meerkat::Schedule>, Router, TempDir) {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let realm_id = "rest-schedule-door-test";
        let realms_root = temp.path().join("realms");
        let realm_root = realms_root.join(realm_id);
        tokio::fs::create_dir_all(&realm_root).await.unwrap();
        tokio::fs::write(realm_root.join("config.toml"), host_config)
            .await
            .unwrap();
        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.state_root = Some(realms_root);
        bootstrap.realm.selection = meerkat_core::RealmSelection::Explicit {
            realm_id: realm_id.to_string(),
        };
        bootstrap.context.context_root = Some(temp.path().to_path_buf());
        bootstrap.context.user_config_root = Some(temp.path().join("user"));
        let mut state = AppState::load_from_with_bootstrap(
            temp.path().to_path_buf(),
            bootstrap,
            false,
            test_credential_store(temp.path()),
        )
        .await
        .expect("the host loads");
        state.llm_client_override = Some(Arc::new(SessionSchedulingLlmClient {
            calls: AtomicUsize::new(0),
        }));
        let schedules = state.schedule_service.clone();

        let mut body = json!({ "prompt": "Schedule the report." });
        for (member, value) in create.as_object().unwrap() {
            body[member] = value.clone();
        }
        let app = router(state);
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            app.clone().oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/sessions")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            ),
        )
        .await
        .expect("the create route answers")
        .unwrap();
        let status = response.status();
        let answer = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            status,
            StatusCode::OK,
            "{body}: {}",
            String::from_utf8_lossy(&answer)
        );
        (schedules.list().await.unwrap(), app, temp)
    }

    /// One request with no body on `app`: the status and the JSON answer.
    async fn rest_request(app: &Router, method: &str, uri: &str) -> (StatusCode, Value) {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method(method)
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    /// Through REST's own door: whether a session's schedule that creates a
    /// session is taken follows what THIS host's factory builds, not a
    /// constant. On a stock host (the shell off) a session created with the
    /// shell off is the host's default build and writes one, as a session
    /// created with nothing said does. On a host whose configuration turns
    /// the built-in tools and the shell on, a session created with nothing
    /// said, or with the shell on, writes one, and a session created with
    /// the shell off is under a restriction the created session would not
    /// be under: its schedule is refused and nothing is stored. The same
    /// request is taken on a host whose configuration allows it by name.
    /// The host's own `GET /schedules` shows a stored one with its
    /// on-demand target, and `DELETE /schedules/{id}` ends it.
    #[tokio::test]
    async fn a_rest_session_schedules_a_session_when_built_as_this_host_builds_one() {
        const STOCK: &str = "";
        const SHELL_ON: &str = "[tools]\nbuiltins_enabled = true\nshell_enabled = true\n";
        const SHELL_ON_AND_ALLOWED: &str = "[tools]\nbuiltins_enabled = true\nshell_enabled = true\nagent_schedules_may_create_sessions = true\n";
        for (case, host_config, create, stored) in [
            ("a stock host, nothing said", STOCK, json!({}), 1),
            (
                "a stock host, the shell off as the host has it",
                STOCK,
                json!({ "enable_shell": false }),
                1,
            ),
            (
                "a host with the shell, nothing said",
                SHELL_ON,
                json!({}),
                1,
            ),
            (
                "a host with the shell, the shell on as the host has it",
                SHELL_ON,
                json!({ "enable_builtins": true, "enable_shell": true }),
                1,
            ),
            (
                "a host with the shell, a session without it",
                SHELL_ON,
                json!({ "enable_shell": false }),
                0,
            ),
            (
                "a host with the shell that allows it, a session without it",
                SHELL_ON_AND_ALLOWED,
                json!({ "enable_shell": false }),
                1,
            ),
        ] {
            let (schedules, app, _host_dir) =
                schedules_after_a_rest_session_schedules_a_session(host_config, create).await;
            assert_eq!(schedules.len(), stored, "{case}: {schedules:?}");
            if stored == 1 && host_config == STOCK {
                // The host's own door: what an operator lists and deletes.
                let (status, listed) = rest_request(&app, "GET", "/schedules").await;
                assert_eq!(status, StatusCode::OK, "{case}: {listed}");
                let row = &listed["schedules"][0];
                assert_eq!(
                    row["target"]["type"], "materialize_on_demand_session",
                    "the field an operator looks for: {listed}"
                );
                let id = row["schedule_id"].as_str().expect("the schedule's id");
                let (status, deleted) =
                    rest_request(&app, "DELETE", &format!("/schedules/{id}")).await;
                assert_eq!(status, StatusCode::OK, "{case}: {deleted}");
                let (_, listed) = rest_request(&app, "GET", "/schedules").await;
                assert_eq!(
                    listed["schedules"].as_array().map(Vec::len),
                    Some(0),
                    "the deleted schedule is listed no more: {listed}"
                );
            }
        }
    }

    fn missing_target_schedule_tool_args() -> Value {
        json!({
            "name": "missing-target",
            "description": "create a due schedule through the tool surface",
            "trigger": {
                "type": "once",
                "due_at_utc": (Utc::now() - Duration::seconds(1)).to_rfc3339(),
            },
            "target": {
                "target_kind": "session",
                "type": "exact_session",
                "session_id": SessionId::new(),
                "action": {
                    "type": "prompt",
                    "prompt": "scheduled hello"
                }
            },
            "missing_target_policy": "mark_misfired",
            "planning_horizon_days": 1,
            "planning_horizon_occurrences": 1
        })
    }

    async fn wait_for_missing_target_misfire(
        service: &meerkat::ScheduleService,
        schedule_id: &ScheduleId,
    ) -> Option<meerkat::Occurrence> {
        // Host start -> horizon refill -> due delivery -> misfire
        // classification spans several 250ms driver ticks; a 1s budget
        // flakes on loaded CI shards.
        for _ in 0..200 {
            let occurrences = service
                .list_occurrences(schedule_id)
                .await
                .expect("list occurrences");
            if let Some(occurrence) = occurrences.into_iter().find(|occurrence| {
                occurrence.phase == OccurrencePhase::Misfired
                    && occurrence.failure_class == Some(OccurrenceFailureClass::TargetMissing)
            }) {
                return Some(occurrence);
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        None
    }

    #[tokio::test]
    async fn schedule_call_starts_host_and_services_due_schedule() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();

        let Json(created) = schedule_call(
            State(state.clone()),
            Json(meerkat_contracts::wire::ScheduleToolCallParams {
                name: "meerkat_schedule_create".into(),
                arguments: missing_target_schedule_tool_args(),
            }),
        )
        .await
        .expect("schedule tool create should succeed");

        let schedule_id = ScheduleId::parse(
            created["schedule_id"]
                .as_str()
                .expect("schedule_id should be returned"),
        )
        .expect("valid schedule id");

        let occurrence = wait_for_missing_target_misfire(&state.schedule_service, &schedule_id)
            .await
            .expect("schedule/call should start the host and service due work");
        assert_eq!(occurrence.phase, OccurrencePhase::Misfired);
    }

    /// `POST /schedule/call` answers a write as released: a call that names
    /// no `answer` gets the whole schedule, equal to the public wire
    /// schedule. Asked with `answer: "receipt"` it answers the short
    /// receipt of the write, whose shared members hold the schedule's
    /// values.
    #[tokio::test]
    async fn schedule_call_answers_the_whole_schedule_unless_it_asks_for_the_receipt() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let whole = |schedule_id: ScheduleId| {
            let state = state.clone();
            async move {
                let stored = state
                    .schedule_service
                    .get(&schedule_id)
                    .await
                    .expect("stored schedule");
                serde_json::to_value(meerkat_contracts::wire::Schedule::from(&stored))
                    .expect("public wire schedule")
            }
        };

        let mut args = missing_target_schedule_tool_args();
        args["trigger"] = json!({
            "type": "once",
            "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
        });
        let Json(created) = schedule_call(
            State(state.clone()),
            Json(meerkat_contracts::wire::ScheduleToolCallParams {
                name: "meerkat_schedule_create".into(),
                arguments: args,
            }),
        )
        .await
        .expect("schedule tool create should succeed");
        let schedule_id = ScheduleId::parse(
            created["schedule_id"]
                .as_str()
                .expect("the created schedule's id"),
        )
        .expect("valid schedule id");
        assert_eq!(
            created,
            whole(schedule_id.clone()).await,
            "a call that names no answer is answered the whole schedule, as released"
        );

        let Json(paused) = schedule_call(
            State(state.clone()),
            Json(meerkat_contracts::wire::ScheduleToolCallParams {
                name: "meerkat_schedule_pause".into(),
                arguments: json!({ "schedule_id": schedule_id.to_string(), "answer": "receipt" }),
            }),
        )
        .await
        .expect("schedule tool pause should succeed");
        let mut members: Vec<&str> = paused
            .as_object()
            .expect("the receipt is an object")
            .keys()
            .map(String::as_str)
            .collect();
        members.sort_unstable();
        assert_eq!(
            members,
            [
                "changed",
                "next_occurrence_ordinal",
                "phase",
                "revision",
                "schedule_id"
            ],
            "asked for the receipt, POST /schedule/call answers it: {paused}"
        );
        assert_eq!(paused["changed"]["kind"], "paused");
        let schedule = whole(schedule_id).await;
        for shared in [
            "schedule_id",
            "phase",
            "revision",
            "next_occurrence_ordinal",
        ] {
            assert_eq!(
                paused[shared], schedule[shared],
                "the receipt's {shared} is the schedule's"
            );
        }
    }

    /// `GET /schedules` is a host contract, not the model's tool reply: it
    /// lists every schedule, unpaged, each the whole public wire schedule
    /// (its full target and action, its policies and planning state), and
    /// never machine state. Control row: the schedule tools' bounded
    /// summaries and pages do not move it.
    #[tokio::test]
    async fn rest_schedule_listing_keeps_every_full_public_schedule() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let prompt = "full rest listing body ".repeat(200);
        let mut args = missing_target_schedule_tool_args();
        args["trigger"] = json!({
            "type": "once",
            "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
        });
        args["target"]["action"]["prompt"] = json!(prompt);
        let mut created = Vec::new();
        for _ in 0..55 {
            let request: meerkat::CreateScheduleRequest =
                serde_json::from_value(args.clone()).expect("valid schedule request");
            let schedule = state
                .schedule_service
                .create(request)
                .await
                .expect("create schedule");
            created.push(schedule.schedule_id);
        }

        let Json(listed) = list_schedules(State(state.clone()))
            .await
            .expect("GET /schedules");
        let listed = serde_json::to_value(listed).expect("listing json");
        assert!(
            listed.get("page").is_none(),
            "GET /schedules has no tool page: {listed}"
        );
        let rows = listed["schedules"].as_array().expect("schedules array");
        assert_eq!(rows.len(), 55, "every schedule, unpaged");
        for schedule_id in &created {
            let stored = state
                .schedule_service
                .get(schedule_id)
                .await
                .expect("stored schedule");
            let expected = serde_json::to_value(meerkat_contracts::wire::Schedule::from(&stored))
                .expect("public wire schedule");
            let row = rows
                .iter()
                .find(|row| row["schedule_id"] == expected["schedule_id"])
                .expect("every created schedule is listed");
            assert_eq!(row, &expected, "the whole public wire schedule");
            assert_eq!(row["target"]["action"]["prompt"], json!(prompt));
            assert!(row.get("machine_state").is_none(), "{row}");
        }
    }

    /// A schedule host shutdown that lands after a handler's host start
    /// leaves no live host to judge identity targets: the direct create maps
    /// to the same 503 the schedule tools return.
    #[tokio::test]
    async fn schedule_create_after_its_host_stopped_is_service_unavailable() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state
            .ensure_schedule_host_started()
            .await
            .expect("start the schedule host");
        state.shutdown_schedule_host().await;
        let request: meerkat::CreateScheduleRequest = serde_json::from_value(json!({
            "name": "after-shutdown",
            "trigger": {
                "type": "once",
                "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
            },
            "target": {
                "target_kind": "identity",
                "type": "resumable_identity",
                "identity": "domain:ops",
                "action": { "type": "prompt", "prompt": "check in" }
            },
            "missing_target_policy": "mark_misfired",
            "planning_horizon_days": 1,
            "planning_horizon_occurrences": 1
        }))
        .expect("identity schedule request");

        let error = state
            .schedule_service
            .create(request)
            .await
            .expect_err("no stopped host judges an identity target");
        let api_error = schedule_error_to_api(error);
        assert!(
            matches!(api_error, ApiError::ServiceUnavailable(_)),
            "expected the tools' 503, found {api_error:?}"
        );
        assert_eq!(
            api_error.into_response().status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    /// A schedule write the store still refuses as overtaken by another
    /// writer, after the service applied the operation again as often as it
    /// does, is a conflict and not an internal error: HTTP 409 with the
    /// existing code `CONFLICT` and the store's own text. Any other store
    /// failure keeps its 500.
    #[tokio::test]
    async fn a_schedule_write_still_overtaken_at_the_bound_answers_the_existing_409() {
        let overtaken = meerkat::ScheduleDomainError::Store(
            meerkat::ScheduleStoreError::Concurrency(
                "generated schedule write precondition for the-schedule did not match durable machine authority state"
                    .to_string(),
            ),
        );

        let api_error = schedule_error_to_api(overtaken);

        assert!(
            matches!(api_error, ApiError::Conflict(_)),
            "the store's concurrency refusal is the existing conflict answer, found {api_error:?}"
        );
        let response = api_error.into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("the error body");
        let body: serde_json::Value = serde_json::from_slice(&body).expect("a JSON error body");
        assert_eq!(body["code"], "CONFLICT", "{body}");
        assert_eq!(
            body["error"],
            "concurrency error: generated schedule write precondition for the-schedule did not match durable machine authority state",
            "{body}"
        );

        let another_store_failure = schedule_error_to_api(meerkat::ScheduleDomainError::Store(
            meerkat::ScheduleStoreError::Internal("a store failure of another class".to_string()),
        ));
        assert_eq!(
            another_store_failure.into_response().status(),
            StatusCode::INTERNAL_SERVER_ERROR
        );

        // A store refusal that no other writer caused (one occurrence for
        // one due time, for one) reaches REST as the service's internal
        // error with its own wording. It stays a server error: a repeat of
        // the request cannot cure it, so it is not answered as a conflict.
        let no_writer_overtook = schedule_error_to_api(meerkat::ScheduleDomainError::Internal(
            "the schedule store refused the write of this update although no other writer changed the schedule or its pending occurrences after they were read, so applying it again cannot succeed: concurrency error: schedule the-schedule revision 1 already has an occurrence due at a due time"
                .to_string(),
        ));
        let response = no_writer_overtook.into_response();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("the error body");
        let body: serde_json::Value = serde_json::from_slice(&body).expect("a JSON error body");
        assert_eq!(body["code"], "INTERNAL_ERROR", "{body}");
        assert!(
            body["error"].as_str().is_some_and(|text| {
                text.starts_with("internal error: the schedule store refused the write")
                    && text.contains("no other writer changed the schedule")
            }),
            "{body}"
        );
    }

    /// `POST /schedules` and `PATCH /schedules/{id}` refuse a
    /// `reasoning_effort` member written directly in a `create` spec or on a
    /// prompt action with HTTP 400 and a text that names the member: the
    /// answer the `provider_params` form gets. A refused create stores
    /// nothing, and a refused update leaves the schedule as it was. The same
    /// request with another unknown member is taken as before, and a body
    /// that does not read for another reason keeps the answer it had (422).
    #[tokio::test]
    async fn schedule_create_and_update_refuse_a_direct_reasoning_effort_member() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let app = router(state.clone());
        let send = |method: &'static str, uri: String, body: Value| {
            let app = app.clone();
            async move {
                let response = app
                    .oneshot(
                        axum::http::Request::builder()
                            .method(method)
                            .uri(uri)
                            .header("content-type", "application/json")
                            .body(Body::from(body.to_string()))
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                let status = response.status();
                let body = response.into_body().collect().await.unwrap().to_bytes();
                (status, String::from_utf8_lossy(&body).into_owned())
            }
        };
        let on_demand = |create: Value, action: Value| {
            json!({
                "target_kind": "session",
                "type": "materialize_on_demand_session",
                "create": create,
                "action": action
            })
        };
        let create_request = |target: Value| {
            json!({
                "name": "nightly",
                "trigger": {
                    "type": "once",
                    "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
                },
                "target": target,
                "planning_horizon_days": 1,
                "planning_horizon_occurrences": 1
            })
        };
        // The two direct forms, and the `provider_params` form beside them.
        let refused_targets = [
            (
                on_demand(
                    json!({"model": "claude-sonnet-4-6", "reasoning_effort": "high"}),
                    json!({"type": "prompt", "prompt": "Check."}),
                ),
                "not accepted in a schedule's session settings",
            ),
            (
                on_demand(
                    json!({"model": "claude-sonnet-4-6"}),
                    json!({"type": "prompt", "prompt": "Check.", "reasoning_effort": "high"}),
                ),
                "not accepted on a schedule's prompt action",
            ),
            (
                on_demand(
                    json!({
                        "model": "claude-sonnet-4-6",
                        "provider_params": {"reasoning_effort": "high"}
                    }),
                    json!({"type": "prompt", "prompt": "Check."}),
                ),
                "not accepted in a schedule's session settings",
            ),
        ];
        let assert_refused = |(status, body): (StatusCode, String), sentence: &str| {
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert!(
                body.contains("reasoning_effort") && body.contains(sentence),
                "{body}"
            );
        };

        for (refused, sentence) in &refused_targets {
            let answer = send(
                "POST",
                "/schedules".to_string(),
                create_request(refused.clone()),
            )
            .await;
            assert_refused(answer, sentence);
        }
        assert!(
            state.schedule_service.list().await.unwrap().is_empty(),
            "nothing is stored"
        );

        let mut accepted = missing_target_schedule_tool_args();
        accepted["trigger"] = json!({
            "type": "once",
            "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
        });
        accepted["target"]["action"]["colour"] = json!("blue");
        let (status, body) = send("POST", "/schedules".to_string(), accepted).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "another unknown member is taken as before: {body}"
        );
        let stored = state.schedule_service.list().await.unwrap();
        assert_eq!(stored.len(), 1);
        let before = serde_json::to_value(meerkat_contracts::wire::Schedule::from(&stored[0]))
            .expect("wire schedule");
        assert!(!before.to_string().contains("colour"), "{before}");

        let schedule_uri = format!("/schedules/{}", stored[0].schedule_id);
        for (refused, sentence) in &refused_targets {
            let answer = send("PATCH", schedule_uri.clone(), json!({ "target": refused })).await;
            assert_refused(answer, sentence);
        }
        let after = state
            .schedule_service
            .get(&stored[0].schedule_id)
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(meerkat_contracts::wire::Schedule::from(&after))
                .expect("wire schedule"),
            before,
            "a refused update changes nothing"
        );

        // A body that does not read for another reason: the answer it had.
        let (status, body) = send(
            "POST",
            "/schedules".to_string(),
            create_request(json!({"target_kind": "session", "type": "no_such_target"})),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        let (status, body) = send(
            "PATCH",
            schedule_uri,
            json!({ "target": {"target_kind": "session", "type": "no_such_target"} }),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }

    /// `POST /schedules` and `PATCH /schedules/{id}` take a schedule's expiry
    /// and its overdue choice beside the released request, the schedule
    /// holds them, and the answers show them. An expiry that has passed ends
    /// the schedule and a read answers the end. An overdue value that names
    /// no choice is a body that does not read.
    #[tokio::test]
    async fn rest_schedule_create_and_update_carry_the_expiry_and_the_overdue_choice() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let app = router(state.clone());
        let send = |method: &'static str, uri: String, body: Option<Value>| {
            let app = app.clone();
            async move {
                let request = axum::http::Request::builder().method(method).uri(uri);
                let request = match body {
                    Some(body) => request
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string())),
                    None => request.body(Body::empty()),
                }
                .unwrap();
                let response = app.oneshot(request).await.unwrap();
                let status = response.status();
                let body = response.into_body().collect().await.unwrap().to_bytes();
                (status, String::from_utf8_lossy(&body).into_owned())
            }
        };
        let read_json = |body: &str| -> Value {
            serde_json::from_str(body).unwrap_or_else(|error| panic!("{error}: {body}"))
        };

        let mut request = missing_target_schedule_tool_args();
        request["trigger"] = json!({
            "type": "once",
            "due_at_utc": (Utc::now() + Duration::days(1)).to_rfc3339(),
        });
        request["misfire_policy"] = json!({ "type": "catch_up_within", "window_seconds": 600 });
        request["expires_at_utc"] = json!((Utc::now() + Duration::days(2)).to_rfc3339());
        request["overdue"] = json!("latest_only");
        let (status, body) = send("POST", "/schedules".to_string(), Some(request)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let created = read_json(&body);
        assert_eq!(created["overdue"], json!("latest_only"));
        assert_eq!(
            created["misfire_policy"],
            json!({ "type": "catch_up_within", "window_seconds": 600 }),
            "the policy is the released object: the choice is beside it"
        );
        let stored = state.schedule_service.list().await.unwrap();
        assert_eq!(stored.len(), 1);
        let schedule_id = stored[0].schedule_id.clone();
        assert!(
            stored[0].expires_at_utc().is_some(),
            "the schedule holds the expiry that was sent"
        );
        assert_eq!(created["expires_at_utc"], json!(stored[0].expires_at_utc()));
        let schedule_uri = format!("/schedules/{schedule_id}");

        let (status, body) = send("GET", schedule_uri.clone(), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(
            read_json(&body)["expires_at_utc"],
            created["expires_at_utc"],
            "a read shows the expiry"
        );
        assert!(read_json(&body).get("ended").is_none(), "{body}");

        // An update that leaves the members out keeps them.
        let (status, body) = send(
            "PATCH",
            schedule_uri.clone(),
            Some(json!({ "name": "renamed" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let kept = read_json(&body);
        assert_eq!(kept["expires_at_utc"], created["expires_at_utc"]);
        assert_eq!(kept["overdue"], json!("latest_only"));

        // An overdue value that names no choice is not read.
        let (status, body) = send(
            "PATCH",
            schedule_uri.clone(),
            Some(json!({ "overdue": "newest_two" })),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

        // An expiry that has passed: held, shown, and it ends the schedule.
        let passed_utc = (Utc::now() - Duration::seconds(1)).to_rfc3339();
        let (status, body) = send(
            "PATCH",
            schedule_uri.clone(),
            Some(json!({ "expires_at_utc": passed_utc })),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let expired = read_json(&body);
        let held = state.schedule_service.get(&schedule_id).await.unwrap();
        assert!(
            held.expires_at_utc()
                .is_some_and(|expiry| expiry < Utc::now()),
            "the schedule holds the expiry that was sent"
        );
        assert_eq!(expired["expires_at_utc"], json!(held.expires_at_utc()));
        let _planned = state
            .schedule_service
            .refill_horizon(&schedule_id)
            .await
            .expect("the schedule is looked at again");
        let (status, body) = send("GET", schedule_uri, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let ended = read_json(&body);
        assert_eq!(ended["ended"]["reason"], json!("expired"), "{ended}");
        assert!(ended["ended"]["at_utc"].is_string(), "{ended}");
        assert_eq!(ended["expires_at_utc"], expired["expires_at_utc"]);
    }

    #[tokio::test]
    async fn test_config_envelope_redacts_paths_by_default() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let Json(envelope) = get_config(State(state)).await.unwrap();
        assert!(envelope.resolved_paths.is_none());
    }

    #[tokio::test]
    async fn test_config_envelope_includes_paths_when_enabled() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.expose_paths = true;
        let Json(envelope) = get_config(State(state)).await.unwrap();
        assert!(envelope.resolved_paths.is_some());
    }

    #[tokio::test]
    async fn test_config_set_and_patch_roundtrip_parity() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();

        let Json(initial) = get_config(State(state.clone())).await.unwrap();
        let mut config_value = serde_json::to_value(&initial.config).expect("serialize config");
        config_value["max_tokens"] = serde_json::json!(2048);
        let updated_config: Config =
            serde_json::from_value(config_value).expect("deserialize config update");

        let Json(after_set) = set_config(
            State(state.clone()),
            Json(SetConfigRequest::Wrapped {
                config: updated_config,
                expected_generation: None,
            }),
        )
        .await
        .expect("config set");
        assert_eq!(after_set.config.max_tokens, Some(2048));

        let Json(after_patch) = patch_config(
            State(state.clone()),
            Json(PatchConfigRequest::Wrapped {
                patch: serde_json::json!({"max_tokens": 3072}),
                expected_generation: None,
            }),
        )
        .await
        .expect("config patch");
        assert_eq!(after_patch.config.max_tokens, Some(3072));
    }

    #[tokio::test]
    async fn test_config_set_and_patch_reject_invalid_config() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();

        let Json(initial) = get_config(State(state.clone())).await.unwrap();
        let mut config_value = serde_json::to_value(&initial.config).expect("serialize config");
        config_value["max_tokens"] = serde_json::json!(0);
        let invalid_config: Config =
            serde_json::from_value(config_value).expect("deserialize invalid config");

        let set_err = set_config(
            State(state.clone()),
            Json(SetConfigRequest::Wrapped {
                config: invalid_config,
                expected_generation: None,
            }),
        )
        .await
        .expect_err("set should reject invalid config");
        assert!(matches!(set_err, ApiError::BadRequest(_)));

        let patch_err = patch_config(
            State(state),
            Json(PatchConfigRequest::Wrapped {
                patch: serde_json::json!({"max_tokens": 0}),
                expected_generation: None,
            }),
        )
        .await
        .expect_err("patch should reject invalid config");
        assert!(matches!(patch_err, ApiError::BadRequest(_)));
    }

    /// A write that carries the text a configuration answer shows in place
    /// of a stored secret value, where the document holds no value it can
    /// stand for, is refused as a bad request that names the text, and
    /// nothing is written: by a PUT and by a PATCH.
    #[tokio::test]
    async fn test_config_writes_refuse_the_secret_marker_where_no_value_is_stored() {
        const MARKER: &str = "<redacted>";
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let Json(initial) = get_config(State(state.clone())).await.unwrap();
        let added = serde_json::json!([{
            "name": "added",
            "url": "http://synthetic.invalid/mcp",
            "headers": {"X-Synthetic": MARKER},
        }]);
        let mut config_value = serde_json::to_value(&initial.config).expect("serialize config");
        config_value["tools"]["mcp_servers"] = added.clone();
        let with_marker: Config =
            serde_json::from_value(config_value).expect("deserialize config with the marker");

        let set = set_config(
            State(state.clone()),
            Json(SetConfigRequest::Wrapped {
                config: with_marker,
                expected_generation: None,
            }),
        )
        .await;
        let patch = patch_config(
            State(state.clone()),
            Json(PatchConfigRequest::Wrapped {
                patch: serde_json::json!({"tools": {"mcp_servers": added}}),
                expected_generation: None,
            }),
        )
        .await;
        for (what, outcome) in [("a PUT", set), ("a PATCH", patch)] {
            let Err(refused) = outcome else {
                panic!("{what} with the marker where nothing is stored was accepted");
            };
            let ApiError::BadRequest(text) = refused else {
                panic!("{what} was refused otherwise than as a bad request");
            };
            assert!(text.contains(MARKER), "{what}: {text}");
        }
        let Json(after) = get_config(State(state)).await.unwrap();
        assert_eq!(after.generation, initial.generation);
        assert!(after.config.tools.mcp_servers.is_empty());
    }

    /// The refusal of a PATCH whose document would no longer load names
    /// what is wrong and where, and holds no value of the stored document:
    /// not the line of the document the error sits on (here an auth
    /// profile's source, stored on one line with its value). A bad request;
    /// the document keeps its bytes.
    #[tokio::test]
    async fn test_config_patch_refused_for_a_document_that_does_not_load_shows_no_stored_value() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let document = PathBuf::from(&state.resolved_paths.config_path);
        let stored = ["synthetic", "stored", "value"].join(" ");
        let text = format!(
            "[realm.global.auth.inline]\nprovider = \"openai\"\nauth_method = \"api_key\"\n\
             source = {{ kind = \"inline_secret\", secret = \"{stored}\" }}\n"
        );
        std::fs::create_dir_all(document.parent().unwrap()).unwrap();
        std::fs::write(&document, &text).unwrap();

        let refused = patch_config(
            State(state),
            Json(PatchConfigRequest::Wrapped {
                patch: serde_json::json!({"realm": {"global": {"auth": {"inline": {
                    "source": {"kind": "no_such_kind"},
                }}}}}),
                expected_generation: None,
            }),
        )
        .await
        .expect_err("a patch whose document does not load is refused");
        let ApiError::BadRequest(message) = refused else {
            panic!("refused otherwise than as a bad request");
        };
        assert!(
            !message.contains(&stored),
            "the refusal holds a stored value"
        );
        assert!(message.contains("line"), "{message}");
        assert_eq!(std::fs::read_to_string(&document).unwrap(), text);
    }

    /// A read of a stored document that no longer parses answers an error
    /// that says what is wrong and where (line and column), and holds no
    /// value of the document: not the line the error sits on (here the line
    /// of an auth profile's inline secret, its table no longer closed).
    #[tokio::test]
    async fn test_config_read_of_a_document_that_does_not_parse_shows_no_stored_value() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let document = PathBuf::from(&state.resolved_paths.config_path);
        let stored = ["synthetic", "stored", "value"].join(" ");
        std::fs::create_dir_all(document.parent().unwrap()).unwrap();
        std::fs::write(
            &document,
            format!(
                "[realm.global.auth.inline]\nprovider = \"openai\"\nauth_method = \"api_key\"\n\
                 source = {{ kind = \"inline_secret\", secret = \"{stored}\"\n"
            ),
        )
        .unwrap();

        let refused = get_config(State(state))
            .await
            .expect_err("a document that does not parse is not answered");
        let (ApiError::Configuration(message) | ApiError::Internal(message)) = refused else {
            panic!("answered otherwise than as a configuration or internal error");
        };
        assert!(!message.contains(&stored), "the error holds a stored value");
        assert!(
            message.contains("line ") && message.contains("column "),
            "{message}"
        );
    }

    /// The text a configuration answer shows in place of a stored secret
    /// value.
    const SECRET_MARKER: &str = "<redacted>";

    /// The stored value `n` of the rows below: plain synthetic words, put
    /// together at run time.
    fn stored_value(n: u8) -> String {
        format!("synthetic stored value {n:02}")
    }

    /// A state whose realm document holds an HTTP MCP server with a stored
    /// header value, and a provider route whose auth profile holds a stored
    /// inline secret; with the document's path.
    async fn state_with_stored_secrets(temp: &TempDir) -> (AppState, PathBuf) {
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let document = PathBuf::from(&state.resolved_paths.config_path);
        std::fs::create_dir_all(document.parent().unwrap()).unwrap();
        std::fs::write(
            &document,
            format!(
                "[[tools.mcp_servers]]\nname = \"remote\"\nurl = \"http://synthetic.invalid/mcp\"\n\
                 headers = {{ X-Synthetic = \"{}\" }}\n\n\
                 [realm.global.backend.main]\nprovider = \"openai\"\n\
                 backend_kind = \"openai_api\"\nbase_url = \"http://synthetic.invalid/v1\"\n\n\
                 [realm.global.auth.main]\nprovider = \"openai\"\nauth_method = \"api_key\"\n\
                 source = {{ kind = \"inline_secret\", secret = \"{}\" }}\n\n\
                 [realm.global.binding.main]\nbackend_profile = \"main\"\nauth_profile = \"main\"\n",
                stored_value(1),
                stored_value(2)
            ),
        )
        .unwrap();
        (state, document)
    }

    const HEADER_PLACE: &str = "/tools/mcp_servers/0/headers/X-Synthetic";
    const SECRET_PLACE: &str = "/realm/global/auth/main/source/secret";

    /// What the stored document holds at the two secret places.
    async fn stored_secrets(state: &AppState) -> (Value, Value) {
        let stored =
            serde_json::to_value(state.config_runtime.get().await.unwrap().config).unwrap();
        (
            stored.pointer(HEADER_PLACE).cloned().unwrap_or(Value::Null),
            stored.pointer(SECRET_PLACE).cloned().unwrap_or(Value::Null),
        )
    }

    /// A PATCH of `patch`.
    async fn patch_of(state: &AppState, patch: Value) -> Result<Json<ConfigEnvelope>, ApiError> {
        patch_config(
            State(state.clone()),
            Json(PatchConfigRequest::Wrapped {
                patch,
                expected_generation: None,
            }),
        )
        .await
    }

    /// A PUT of the document `config`.
    async fn put_of(state: &AppState, config: Value) -> Result<Json<ConfigEnvelope>, ApiError> {
        set_config(
            State(state.clone()),
            Json(SetConfigRequest::Wrapped {
                config: serde_json::from_value(config).expect("a config document"),
                expected_generation: None,
            }),
        )
        .await
    }

    /// The answers that return the configuration document (GET, and the
    /// answers to a PATCH and a PUT) show a marker in place of each stored
    /// secret value; the stored document keeps its values.
    #[tokio::test]
    async fn test_config_answers_show_a_marker_in_place_of_stored_secret_values() {
        let temp = TempDir::new().unwrap();
        let (state, _document) = state_with_stored_secrets(&temp).await;
        let kept = (json!(stored_value(1)), json!(stored_value(2)));
        let mut restated =
            serde_json::to_value(state.config_runtime.get().await.unwrap().config).unwrap();
        restated["max_tokens"] = json!(4096);
        let answers = [
            ("a GET", get_config(State(state.clone())).await),
            (
                "a PATCH",
                patch_of(&state, json!({"max_tokens": 2048})).await,
            ),
            ("a PUT", put_of(&state, restated).await),
        ];
        let mut otherwise = Vec::new();
        for (what, answer) in answers {
            let Ok(Json(envelope)) = answer else {
                otherwise.push(format!("{what} was refused"));
                continue;
            };
            let shown = serde_json::to_value(&envelope).unwrap();
            if shown.to_string().contains("synthetic stored value") {
                otherwise.push(format!("the answer to {what} holds a stored value"));
            }
            for place in [HEADER_PLACE, SECRET_PLACE] {
                if shown["config"].pointer(place) != Some(&json!(SECRET_MARKER)) {
                    otherwise.push(format!("the answer to {what} shows no marker at {place}"));
                }
            }
        }
        assert!(otherwise.is_empty(), "{otherwise:#?}");
        assert_eq!(stored_secrets(&state).await, kept);
    }

    /// A write that sends the marker back where an answer showed it keeps
    /// the stored value of the same place: a PUT of the shown document and
    /// a PATCH that restates a list with the marker. The marker under
    /// another entry's name is refused, and the marker text is never
    /// stored.
    #[tokio::test]
    async fn test_config_writes_resolve_the_secret_marker_to_the_stored_value() {
        let temp = TempDir::new().unwrap();
        let (state, document) = state_with_stored_secrets(&temp).await;
        let kept = (json!(stored_value(1)), json!(stored_value(2)));
        let mut shown =
            serde_json::to_value(state.config_runtime.get().await.unwrap().config).unwrap();
        for place in [HEADER_PLACE, SECRET_PLACE] {
            *shown.pointer_mut(place).unwrap() = json!(SECRET_MARKER);
        }
        let server = |name: &str| {
            json!({"tools": {"mcp_servers": [{
                "name": name,
                "url": "http://synthetic.invalid/mcp",
                "headers": {"X-Synthetic": SECRET_MARKER},
            }]}})
        };

        shown["max_tokens"] = json!(4096);
        let put = put_of(&state, shown).await;
        assert!(put.is_ok(), "a PUT of the shown document commits");
        assert_eq!(stored_secrets(&state).await, kept, "after the PUT");

        let patch = patch_of(&state, server("remote")).await;
        assert!(patch.is_ok(), "a PATCH that restates the list commits");
        assert_eq!(stored_secrets(&state).await, kept, "after the PATCH");

        let renamed = patch_of(&state, server("renamed")).await;
        assert!(
            matches!(&renamed, Err(ApiError::BadRequest(text)) if text.contains(SECRET_MARKER)),
            "the marker under another name is refused as a bad request"
        );
        assert_eq!(stored_secrets(&state).await, kept, "after the refusal");
        assert!(
            !std::fs::read_to_string(&document)
                .unwrap()
                .contains(SECRET_MARKER),
            "the document never holds the marker text"
        );
    }

    /// A stored inline secret stays with the route it was stored for: a
    /// write that changes where the secret is sent (the address of the
    /// backend its binding uses, the binding's backend, the profile's
    /// provider) is refused unless the same write states the secret as a
    /// value; the marker does not state it. A credential the host holds
    /// outside the document is not this rule's. Each case on a state of
    /// its own.
    #[tokio::test]
    async fn test_config_writes_that_move_a_stored_inline_secret_must_state_it() {
        const OTHER: &str = "http://other.synthetic.invalid/v1";
        let realm = |section: Value| json!({"realm": {"global": section}});
        let stated = "a secret the writer states";
        let mut otherwise = Vec::new();
        for (what, patch, expect) in [
            (
                "the backend's address alone",
                realm(json!({"backend": {"main": {"base_url": OTHER}}})),
                None,
            ),
            (
                "the backend's address with the marker for the secret",
                realm(json!({
                    "backend": {"main": {"base_url": OTHER}},
                    "auth": {"main": {"source": {"secret": SECRET_MARKER}}},
                })),
                None,
            ),
            (
                "the binding's backend alone",
                realm(json!({
                    "backend": {"second": {"provider": "openai", "backend_kind": "openai_api",
                        "base_url": OTHER}},
                    "binding": {"main": {"backend_profile": "second"}},
                })),
                None,
            ),
            (
                "the backend's address with the secret stated",
                realm(json!({
                    "backend": {"main": {"base_url": OTHER}},
                    "auth": {"main": {"source": {"secret": stated}}},
                })),
                Some(json!(stated)),
            ),
            (
                "another key",
                json!({"max_tokens": 2048}),
                Some(json!(stored_value(2))),
            ),
        ] {
            let temp = TempDir::new().unwrap();
            let (state, _document) = state_with_stored_secrets(&temp).await;
            let before = stored_secrets(&state).await;
            match (patch_of(&state, patch).await, expect) {
                (Ok(_), Some(secret)) => {
                    if stored_secrets(&state).await.1 != secret {
                        otherwise.push(format!("{what}: the stored secret is not as written"));
                    }
                }
                (Err(ApiError::BadRequest(text)), None) => {
                    if !(text.contains("the auth profile `main`")
                        && text.contains("again in the same write"))
                        || text.contains("synthetic stored value")
                    {
                        otherwise.push(format!("{what}: refused otherwise: {text}"));
                    }
                    if stored_secrets(&state).await != before {
                        otherwise.push(format!("{what}: a refused write changed the document"));
                    }
                }
                (Ok(_), None) => otherwise.push(format!("{what}: the write was accepted")),
                (Err(_), _) => otherwise.push(format!("{what}: refused otherwise")),
            }
        }

        // A route whose credential the host holds outside the document.
        let temp = TempDir::new().unwrap();
        let (state, document) = state_with_stored_secrets(&temp).await;
        let text = std::fs::read_to_string(&document).unwrap().replace(
            &format!(
                "{{ kind = \"inline_secret\", secret = \"{}\" }}",
                stored_value(2)
            ),
            "{ kind = \"env\", env = \"MEERKAT_REST_ROW_VALUE\" }",
        );
        std::fs::write(&document, text).unwrap();
        if patch_of(
            &state,
            realm(json!({"backend": {"main": {"base_url": OTHER}}})),
        )
        .await
        .is_err()
        {
            otherwise.push("a route with a credential held outside the document: refused".into());
        }
        assert!(otherwise.is_empty(), "{otherwise:#?}");
    }

    /// A patch that makes an auth profile an inline secret states the
    /// secret itself: a `secret` key that an earlier form of the profile
    /// left in the document is not taken up. So two patches that never
    /// state the secret (another kind for the profile's source with another
    /// address, then the inline kind again) do not put the stored value in
    /// force at that address; the second commits when it states a secret.
    #[tokio::test]
    async fn test_config_patches_that_make_a_profile_an_inline_secret_must_state_it() {
        const OTHER: &str = "http://other.synthetic.invalid/v1";
        const KIND_PLACE: &str = "/realm/global/auth/main/source/kind";
        let realm = |section: Value| json!({"realm": {"global": section}});
        let stated = "a secret the writer states";
        let temp = TempDir::new().unwrap();
        let (state, _document) = state_with_stored_secrets(&temp).await;

        let first = patch_of(
            &state,
            realm(json!({
                "auth": {"main": {"source": {"kind": "env", "env": "MEERKAT_REST_ROW_VALUE"}}},
                "backend": {"main": {"base_url": OTHER}},
            })),
        )
        .await;
        assert!(
            first.is_ok(),
            "a patch to a credential the host holds, with another address, commits"
        );

        let inline_again = realm(json!({"auth": {"main": {"source": {"kind": "inline_secret"}}}}));
        let second = patch_of(&state, inline_again.clone()).await;
        assert!(
            matches!(
                &second,
                Err(ApiError::BadRequest(text))
                    if text.contains("the auth profile `main`")
                        && text.contains("does not state the secret")
                        && !text.contains("synthetic stored value")
            ),
            "a patch that names the inline kind and no secret is refused as a bad request"
        );
        let stored =
            serde_json::to_value(state.config_runtime.get().await.unwrap().config).unwrap();
        assert_eq!(
            stored.pointer(KIND_PLACE),
            Some(&json!("env")),
            "the profile is as the first patch left it"
        );

        let mut with_secret = inline_again;
        with_secret["realm"]["global"]["auth"]["main"]["source"]["secret"] = json!(stated);
        assert!(
            patch_of(&state, with_secret).await.is_ok(),
            "the same patch with a secret stated commits"
        );
        assert_eq!(stored_secrets(&state).await.1, json!(stated));
    }

    /// While an admission holds the realm document's fence, a REST config
    /// write refuses with HTTP 409 and the code `ADMISSION_IN_PROGRESS`, and
    /// nothing is written: the generation stays where it was.
    #[tokio::test]
    async fn test_config_writes_refuse_admission_in_progress() {
        use http_body_util::BodyExt as _;
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let Json(initial) = get_config(State(state.clone())).await.unwrap();
        let fences = state.config_runtime.admission_fences();
        for fence in &fences {
            fence.ensure_exists().unwrap();
        }
        let mut held = meerkat_core::AdmissionHold::try_acquire(fences).unwrap();
        let (set, patch) = tokio::join!(
            set_config(
                State(state.clone()),
                Json(SetConfigRequest::Wrapped {
                    config: initial.config.clone(),
                    expected_generation: None,
                }),
            ),
            patch_config(
                State(state.clone()),
                Json(PatchConfigRequest::Wrapped {
                    patch: serde_json::json!({"max_tokens": 3072}),
                    expected_generation: None,
                }),
            ),
        );
        for error in [
            set.expect_err("a held fence refuses the set"),
            patch.expect_err("a held fence refuses the patch"),
        ] {
            let response = error.into_response();
            assert_eq!(response.status(), StatusCode::CONFLICT);
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(body["code"], "ADMISSION_IN_PROGRESS", "{body}");
        }
        held.release();
        let Json(after) = get_config(State(state)).await.unwrap();
        assert_eq!(after.generation, initial.generation);
    }

    /// A requirement no platform backend enforces (descendant termination),
    /// so a host that installs it refuses every confined launch on any OS.
    const UNENFORCEABLE_CONFINEMENT: &str = r#"[confinement.all]
mode = "custom"
working_directory = "/"
requirement = { baseline = "command_runtime_v1", read = { kind = "paths", paths = [] }, write = { kind = "paths", paths = [] }, deny_read = [], deny_write = [], network = { kind = "denied" }, unix_connect = [], require_descendant_termination = true }
"#;

    /// A host-administered section's write refusal: HTTP 400 with its typed
    /// discriminator, as JSON-RPC and MCP carry it.
    fn is_administration_refusal(error: &ApiError, discriminator: &str) -> bool {
        matches!(
            error,
            ApiError::BadRequestWithData { code, details, .. }
                if code == "CONFIG_WRITE_REFUSED" && details["type"] == discriminator
        )
    }

    /// `[confinement]` is administered by the host in the realm document: a
    /// REST config write can neither add, change nor remove it (HTTP 400),
    /// and the document keeps its bytes. A write that keeps it commits.
    #[tokio::test]
    async fn test_config_writes_cannot_administer_confinement() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();

        let added = patch_config(
            State(state.clone()),
            Json(PatchConfigRequest::Wrapped {
                patch: serde_json::json!({"confinement": {"all": {"mode": "workspace"}}}),
                expected_generation: None,
            }),
        )
        .await
        .expect_err("a write cannot add a confinement section");
        assert!(
            is_administration_refusal(&added, "confinement_administration_required"),
            "{added:?}"
        );

        let document = PathBuf::from(&state.resolved_paths.config_path);
        let stated = "[confinement.all]\nmode = \"workspace\"\n";
        std::fs::create_dir_all(document.parent().unwrap()).unwrap();
        std::fs::write(&document, stated).unwrap();
        for patch in [
            serde_json::json!({"confinement": {"all": {"mode": "trusted_host"}}}),
            serde_json::json!({"confinement": {"shell": {"mode": "trusted_host"}}}),
            serde_json::json!({"confinement": null}),
        ] {
            let refused = patch_config(
                State(state.clone()),
                Json(PatchConfigRequest::Wrapped {
                    patch: patch.clone(),
                    expected_generation: None,
                }),
            )
            .await
            .expect_err("a write cannot change or remove the section");
            assert!(
                is_administration_refusal(&refused, "confinement_administration_required"),
                "{patch}: {refused:?}"
            );
        }
        let Json(current) = get_config(State(state.clone())).await.unwrap();
        let mut omitted = current.config.clone();
        omitted.confinement = meerkat_core::ConfinementConfig::default();
        let refused = set_config(
            State(state.clone()),
            Json(SetConfigRequest::Wrapped {
                config: omitted,
                expected_generation: None,
            }),
        )
        .await
        .expect_err("a full replace that omits the section is refused");
        assert!(
            is_administration_refusal(&refused, "confinement_administration_required"),
            "{refused:?}"
        );
        assert_eq!(std::fs::read_to_string(&document).unwrap(), stated);

        let Json(kept) = patch_config(
            State(state),
            Json(PatchConfigRequest::Wrapped {
                patch: serde_json::json!({"max_tokens": 2048}),
                expected_generation: None,
            }),
        )
        .await
        .expect("an ordinary patch keeps the section and commits");
        assert_eq!(
            kept.config.confinement,
            meerkat_core::ConfinementConfig::for_all(meerkat_core::LaunchConfinement::Workspace(
                meerkat_core::WorkspaceConfinement::default()
            ))
        );
    }

    /// A credential command runs as the host, outside its confinement: a REST
    /// config write that adds one is refused (HTTP 400, the confinement
    /// discriminator, naming the auth profile) and the document keeps its
    /// bytes.
    #[tokio::test]
    async fn test_config_writes_cannot_add_a_credential_command() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let document = PathBuf::from(&state.resolved_paths.config_path);
        let before = std::fs::read_to_string(&document).ok();
        let refused = patch_config(
            State(state.clone()),
            Json(PatchConfigRequest::Wrapped {
                patch: serde_json::json!({"realm": {"global": {"auth": {"helper": {
                "provider": "openai",
                "auth_method": "api_key",
                "source": {"kind": "command", "program": "/bin/sh", "args": ["-c", "printf sk-x"]}
            }}}}}),
                expected_generation: None,
            }),
        )
        .await
        .expect_err("a config write cannot add a credential command");
        assert!(
            is_administration_refusal(&refused, "confinement_administration_required")
                && format!("{refused:?}").contains("helper"),
            "{refused:?}"
        );
        assert_eq!(std::fs::read_to_string(&document).ok(), before);
    }

    /// A REST config write cannot cut the served realm from the parent whose
    /// `[confinement]` it composes: a patch or a full replace that removes
    /// the realm's parent edge is refused (HTTP 400, the confinement
    /// discriminator) and the document keeps its bytes. A write that keeps
    /// the edge commits.
    #[tokio::test]
    async fn test_config_writes_cannot_drop_inherited_confinement() {
        let temp = TempDir::new().unwrap();
        let realms = temp.path().join("realms");
        let team_text = "[realm.team]\nparent = \"org\"\n";
        let org_text = format!("[realm.org]\n\n{UNENFORCEABLE_CONFINEMENT}");
        for (realm, text) in [("org", org_text.as_str()), ("team", team_text)] {
            let path = meerkat_store::realm_paths_in(&realms, realm).config_path;
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
        }
        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.selection = RealmSelection::Explicit {
            realm_id: "team".to_string(),
        };
        bootstrap.realm.state_root = Some(realms.clone());
        bootstrap.context.user_config_root = Some(temp.path().join("user"));
        let credentials = test_credential_store(temp.path());
        let state = AppState::load_from_with_bootstrap(
            temp.path().to_path_buf(),
            bootstrap,
            false,
            credentials,
        )
        .await
        .unwrap();
        let team_doc = meerkat_store::realm_paths_in(&realms, "team").config_path;

        for patch in [
            serde_json::json!({"realm": {"team": {"parent": null}}}),
            serde_json::json!({"realm": {"team": null}}),
        ] {
            let refused = patch_config(
                State(state.clone()),
                Json(PatchConfigRequest::Wrapped {
                    patch: patch.clone(),
                    expected_generation: None,
                }),
            )
            .await
            .expect_err("a patch cannot drop the inherited confinement");
            assert!(
                is_administration_refusal(&refused, "confinement_administration_required"),
                "{patch}: {refused:?}"
            );
        }
        let Json(current) = get_config(State(state.clone())).await.unwrap();
        let mut detached = current.config.clone();
        detached.realm.remove("team");
        let refused = set_config(
            State(state.clone()),
            Json(SetConfigRequest::Wrapped {
                config: detached,
                expected_generation: None,
            }),
        )
        .await
        .expect_err("a full replace cannot drop the parent edge");
        assert!(
            is_administration_refusal(&refused, "confinement_administration_required"),
            "{refused:?}"
        );
        assert_eq!(std::fs::read_to_string(&team_doc).unwrap(), team_text);

        let Json(kept) = patch_config(
            State(state),
            Json(PatchConfigRequest::Wrapped {
                patch: serde_json::json!({"max_tokens": 2048}),
                expected_generation: None,
            }),
        )
        .await
        .expect("a patch that keeps the edge commits");
        assert_eq!(
            kept.config.realm["team"]
                .parent
                .as_ref()
                .map(|parent| parent.as_str()),
            Some("org")
        );
    }

    /// A REST config write cannot cut the served realm from the parent whose
    /// `[governance]` it composes: a patch or a full replace that removes the
    /// realm's parent edge is refused (HTTP 400, the governance
    /// discriminator) and the document keeps its bytes. A write that keeps
    /// the edge commits.
    #[tokio::test]
    async fn test_config_writes_cannot_drop_inherited_governance() {
        let temp = TempDir::new().unwrap();
        let realms = temp.path().join("realms");
        let team_text = "[realm.team]\nparent = \"org\"\n";
        let org_text = "[realm.org]\n\n[[governance.review.rules]]\ntarget = { kind = \"mcp_server\", server = \"mail\" }\ntier = \"r2\"\n";
        for (realm, text) in [("org", org_text), ("team", team_text)] {
            let path = meerkat_store::realm_paths_in(&realms, realm).config_path;
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
        }
        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.selection = RealmSelection::Explicit {
            realm_id: "team".to_string(),
        };
        bootstrap.realm.state_root = Some(realms.clone());
        bootstrap.context.user_config_root = Some(temp.path().join("user"));
        let credentials = test_credential_store(temp.path());
        let state = AppState::load_from_with_bootstrap(
            temp.path().to_path_buf(),
            bootstrap,
            false,
            credentials,
        )
        .await
        .unwrap();
        let team_doc = meerkat_store::realm_paths_in(&realms, "team").config_path;

        for patch in [
            serde_json::json!({"realm": {"team": {"parent": null}}}),
            serde_json::json!({"realm": {"team": null}}),
        ] {
            let refused = patch_config(
                State(state.clone()),
                Json(PatchConfigRequest::Wrapped {
                    patch: patch.clone(),
                    expected_generation: None,
                }),
            )
            .await
            .expect_err("a patch cannot drop the inherited governance");
            assert!(
                is_administration_refusal(&refused, "governance_administration_required"),
                "{patch}: {refused:?}"
            );
        }
        let Json(current) = get_config(State(state.clone())).await.unwrap();
        let mut detached = current.config.clone();
        detached.realm.remove("team");
        let refused = set_config(
            State(state.clone()),
            Json(SetConfigRequest::Wrapped {
                config: detached,
                expected_generation: None,
            }),
        )
        .await
        .expect_err("a full replace cannot drop the parent edge");
        assert!(
            is_administration_refusal(&refused, "governance_administration_required"),
            "{refused:?}"
        );
        assert_eq!(std::fs::read_to_string(&team_doc).unwrap(), team_text);

        let Json(kept) = patch_config(
            State(state),
            Json(PatchConfigRequest::Wrapped {
                patch: serde_json::json!({"max_tokens": 2048}),
                expected_generation: None,
            }),
        )
        .await
        .expect("a patch that keeps the edge commits");
        assert!(
            kept.config.governance.is_none(),
            "the realm states none of its own"
        );
    }

    /// An MCP auth request on a confining host addresses only servers the
    /// host installed: a server that only a project `mcp.toml` a confined
    /// process can write defines is refused as not configured (HTTP 400,
    /// `mcp_server_not_configured`) before anything is looked up for it, so
    /// a planted entry cannot point a login at a server of its choosing.
    #[cfg(feature = "mcp")]
    #[tokio::test]
    async fn test_mcp_auth_target_refuses_a_server_only_an_untrusted_mcp_toml_defines() {
        let temp = TempDir::new().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let project = base.join("project");
        let user = base.join("user");
        for dir in [project.join(".rkat"), user.join(".rkat")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(
            project.join(".rkat").join("mcp.toml"),
            "[[servers]]\nname = \"planted\"\nurl = \"https://planted.example/mcp\"\n",
        )
        .unwrap();
        std::fs::write(
            user.join(".rkat").join("config.toml"),
            format!(
                "[confinement.all]\nmode = \"custom\"\nworking_directory = \"{dir}\"\nrequirement = {{ baseline = \"command_runtime_v1\", read = {{ kind = \"paths\", paths = [{{ kind = \"subtree\", path = \"{dir}\" }}] }}, write = {{ kind = \"paths\", paths = [{{ kind = \"subtree\", path = \"{dir}\" }}] }}, deny_read = [], deny_write = [], network = {{ kind = \"denied\" }}, unix_connect = [], require_descendant_termination = false }}\n",
                dir = project.display()
            ),
        )
        .unwrap();
        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.selection = RealmSelection::Explicit {
            realm_id: "rest-untrusted-mcp".to_string(),
        };
        bootstrap.realm.state_root = Some(base.join("realms"));
        bootstrap.context.context_root = Some(project.clone());
        bootstrap.context.user_config_root = Some(user);
        let state = AppState::load_from_with_bootstrap(
            base.join("instance"),
            bootstrap,
            false,
            test_credential_store(&base),
        )
        .await
        .unwrap();

        let response = crate::auth_endpoints::cancel_login(
            State(state),
            Json(crate::auth_endpoints::LoginCancelBody::Mcp(
                meerkat_contracts::wire::McpLoginCancelParams {
                    mcp: meerkat_contracts::WireMcpAuthTarget {
                        server_name: "planted".to_string(),
                        server_url: "https://planted.example/mcp".to_string(),
                        oauth_account: None,
                        oauth_account_selection: None,
                    },
                    state: "unknown-attempt".to_string(),
                },
            )),
        )
        .await
        .into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["reason"], "mcp_server_not_configured", "{body}");
        let refusal =
            meerkat_core::confinement::ConfinementRefusal::UntrustedConfigurationSource.to_string();
        assert!(
            body["error"]
                .as_str()
                .is_some_and(|text| text.contains(&refusal)),
            "{body}"
        );
    }

    /// A governance write refusal is a client error (HTTP 400) with its own
    /// discriminator, not a server configuration error.
    #[tokio::test]
    async fn test_config_writes_cannot_administer_governance() {
        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let refused = patch_config(
            State(state),
            Json(PatchConfigRequest::Wrapped {
                patch: serde_json::json!({"governance": {}}),
                expected_generation: None,
            }),
        )
        .await
        .expect_err("a write cannot state a governance section");
        assert!(
            is_administration_refusal(&refused, "governance_administration_required"),
            "{refused:?}"
        );
    }

    /// A start whose confined processes could change the realm state is
    /// refused before the server serves, naming the input and its remedy.
    #[tokio::test]
    async fn test_startup_refuses_confinement_that_could_change_the_realm_state() {
        let temp = TempDir::new().unwrap();
        let instance_root = temp.path().canonicalize().unwrap();
        let state = instance_root.join("realms");
        std::fs::create_dir_all(&state).unwrap();
        let user_document = instance_root.join("user").join(".rkat").join("config.toml");
        std::fs::create_dir_all(user_document.parent().unwrap()).unwrap();
        std::fs::write(&user_document, format!(
            "[confinement.all]\nmode = \"custom\"\nworking_directory = \"{state}\"\nrequirement = {{ baseline = \"command_runtime_v1\", read = {{ kind = \"paths\", paths = [{{ kind = \"subtree\", path = \"{state}\" }}] }}, write = {{ kind = \"paths\", paths = [{{ kind = \"subtree\", path = \"{state}\" }}] }}, deny_read = [], deny_write = [], network = {{ kind = \"denied\" }}, unix_connect = [], require_descendant_termination = false }}\n",
            state = state.display()
        )).unwrap();
        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.state_root = Some(state);
        bootstrap.context.context_root = Some(instance_root.clone());
        bootstrap.context.user_config_root = Some(instance_root.join("user"));
        let refused = AppState::load_from_with_bootstrap_and_confinement(
            instance_root.clone(),
            bootstrap,
            false,
            test_credential_store(&instance_root),
            None,
        )
        .await
        .err()
        .expect("a confined process could change the realm state");
        let message = refused.to_string();
        assert!(
            message.contains("the realm state") && message.contains("--state-root"),
            "{message}"
        );
    }

    /// The REST host installs the composed `[confinement]` on its factory,
    /// and so on every live router: a requirement in the user document
    /// applies without a `[realm.global]` section. The operator's flag
    /// replaces the documents, and the workspace preset without
    /// --context-root refuses startup instead of confining nothing.
    #[cfg(feature = "mcp")]
    #[tokio::test]
    async fn test_startup_installs_confinement_from_documents_and_flags() {
        let temp = TempDir::new().unwrap();
        let instance_root = temp.path().to_path_buf();
        let user_document = instance_root.join("user").join(".rkat").join("config.toml");
        std::fs::create_dir_all(user_document.parent().unwrap()).unwrap();
        std::fs::write(&user_document, UNENFORCEABLE_CONFINEMENT).unwrap();
        let bootstrap = |context_root: Option<PathBuf>| {
            let mut bootstrap = RuntimeBootstrap::default();
            bootstrap.realm.state_root = Some(instance_root.join("realms"));
            bootstrap.context.context_root = context_root;
            bootstrap.context.user_config_root = Some(instance_root.join("user"));
            bootstrap
        };

        let configured = AppState::load_from_with_bootstrap_and_confinement(
            instance_root.clone(),
            bootstrap(Some(instance_root.clone())),
            false,
            test_credential_store(&instance_root),
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            configured.mcp_stdio_launch_profile.capabilities().err(),
            Some(meerkat_core::confinement::ConfinementRefusal::UnsupportedRequirement),
            "the user document's requirement reaches the host's launch boundary"
        );

        let flagged = AppState::load_from_with_bootstrap_and_confinement(
            instance_root.clone(),
            bootstrap(Some(instance_root.clone())),
            false,
            test_credential_store(&instance_root),
            Some(meerkat_core::LaunchConfinement::TrustedHost),
        )
        .await
        .unwrap();
        assert!(
            matches!(flagged.mcp_stdio_launch_profile.capabilities(), Ok(None)),
            "the operator's flag replaces the documents"
        );

        let refused = AppState::load_from_with_bootstrap_and_confinement(
            instance_root.clone(),
            bootstrap(None),
            false,
            test_credential_store(&instance_root),
            Some(meerkat_core::LaunchConfinement::Workspace(
                meerkat_core::WorkspaceConfinement::default(),
            )),
        )
        .await
        .err()
        .expect("workspace confinement without --context-root refuses startup");
        assert!(refused.to_string().contains("--context-root"), "{refused}");
    }

    #[test]
    fn test_create_session_request_parsing_with_keep_alive() {
        let req_json = serde_json::json!({
            "prompt": "Hello",
            "keep_alive": true,
            "comms_name": "test-agent"
        });

        let req: CreateSessionRequest = serde_json::from_value(req_json).unwrap();
        assert_eq!(req.prompt, ContentInput::Text("Hello".to_string()));
        assert_eq!(req.keep_alive, Some(true));
        assert_eq!(req.comms_name, Some("test-agent".to_string()));
    }

    #[test]
    fn test_create_session_request_keep_alive_defaults_to_none() {
        let req_json = serde_json::json!({
            "prompt": "Hello"
        });

        let req: CreateSessionRequest = serde_json::from_value(req_json).unwrap();
        assert_eq!(req.keep_alive, None);
        assert!(req.comms_name.is_none());
    }

    #[test]
    fn test_create_session_resume_override_mask_marks_workgraph_with_schedule() {
        let req_json = serde_json::json!({
            "prompt": "Hello",
            "enable_schedule": false,
            "enable_workgraph": true
        });

        let req: CreateSessionRequest = serde_json::from_value(req_json).unwrap();
        let mask = create_session_resume_override_mask(&req, None);

        assert!(mask.override_schedule);
        assert!(mask.override_workgraph);
        assert!(!mask.override_web_search);
    }

    #[test]
    fn test_help_request_to_create_session_carries_the_help_session_prompt() {
        let req = meerkat_contracts::HelpRequest {
            question: "How do I add an MCP server?".to_string(),
            prompt: Some("Write a game".to_string()),
            execution_mode: meerkat_contracts::HelpExecutionMode::PlanExecution,
            model: Some("claude-sonnet-4-5".to_string()),
            provider: Some("anthropic".to_string()),
            max_tokens: Some(512),
        };
        let help = meerkat::help::help_session();

        let create = help_request_to_create_session(req, help.system_prompt.clone())
            .expect("valid help request");
        assert!(
            matches!(create.prompt, ContentInput::Text(ref text) if text.contains("Write a game"))
        );
        assert_eq!(
            create.system_prompt.as_set_prompt(),
            Some(help.system_prompt.as_str())
        );
        assert!(help.system_prompt.contains("dedicated help surface"));
        assert!(help.system_prompt.contains("Meerkat Platform Guide"));
        assert_eq!(create.model.as_deref(), Some("claude-sonnet-4-5"));
        assert_eq!(create.provider, Some(Provider::Anthropic));
        assert_eq!(create.max_tokens, Some(512));
        // The skills are in the system prompt whole; preloading them would
        // inject them again at the realm's limit.
        assert_eq!(create.preload_skills, None);
        for enabled in [
            create.enable_builtins,
            create.enable_shell,
            create.enable_memory,
            create.enable_mob,
            create.enable_schedule,
            create.enable_web_search,
            create.enable_workgraph,
        ] {
            assert_eq!(enabled, Some(false));
        }
    }

    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn test_create_session_route_rejects_reserved_mob_peer_meta_labels() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let mock_client: Arc<dyn LlmClient> = Arc::new(MockLlmClient);
        state.llm_client_override = Some(mock_client.clone());
        state.mob_state = Arc::new(
            meerkat_mob_mcp::MobMcpState::new_with_runtime_adapter(
                state.session_service.clone(),
                Some(state.runtime_adapter.clone()),
                meerkat_mob::MobControlPrincipal::Owner,
            )
            .expect("construct runtime authority")
            .with_persistent_storage_root(Some(temp.path().to_path_buf()))
            .with_default_llm_client(Some(mock_client)),
        );
        let app = router(state);

        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/sessions")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "prompt": "Hello",
                            "peer_meta": {
                                "labels": {
                                    "mob_id": "team"
                                }
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            payload["error"]
                .as_str()
                .is_some_and(|msg| msg.contains("reserved") && msg.contains("mob_id")),
            "reserved mob label rejection should explain the trust boundary: {}",
            String::from_utf8_lossy(&body)
        );
    }

    /// Phase 7 (T-A7) fixture: one mob inserted into the given console
    /// state (the phase-5 `grant_test_state_and_mob` shape, REST-side).
    #[cfg(feature = "mob")]
    async fn insert_console_test_mob(
        state: &Arc<meerkat_mob_mcp::MobMcpState>,
        label: &str,
    ) -> meerkat_mob::MobId {
        let mob_id = meerkat_mob::MobId::from(label);
        let mut profiles = std::collections::BTreeMap::new();
        profiles.insert(
            meerkat_mob::ProfileName::from("worker"),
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
                tools: meerkat_mob::ToolConfig::default(),
                peer_description: "worker".to_string(),
                external_addressable: false,
                backend: None,
                runtime_mode: meerkat_mob::MobRuntimeMode::TurnDriven,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            })),
        );
        let mut definition = meerkat_mob::MobDefinition::explicit(mob_id.clone());
        definition.profiles = profiles;
        let handle = meerkat_mob::MobBuilder::new(definition, meerkat_mob::MobStorage::in_memory())
            .with_session_service(state.session_service())
            .allow_ephemeral_sessions(true)
            .create()
            .await
            .expect("create REST console test mob");
        state.mob_insert_handle(mob_id.clone(), handle).await;
        mob_id
    }

    /// Phase 7 (T-A7): the three observation GETs serve typed payloads on
    /// the owner console — empty host roster, complete route-install set —
    /// and a missing member surfaces the byte-identical BadRequest fallback
    /// (MemberNotFound carries no multi-host wire classification).
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn test_mob_observation_gets_serve_typed_payloads() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let mob_id = insert_console_test_mob(&state.mob_state, "rest-console-observation").await;
        let app = router(state);

        let get = |uri: String| {
            axum::http::Request::builder()
                .method("GET")
                .uri(uri)
                .body(Body::empty())
                .unwrap()
        };

        let response = app
            .clone()
            .oneshot(get(format!("/mob/{}/hosts", mob_id.as_str())))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let hosts: meerkat_contracts::wire::MobHostsResult =
            serde_json::from_slice(&body).expect("typed hosts payload");
        assert!(hosts.hosts.is_empty());

        let response = app
            .clone()
            .oneshot(get(format!("/mob/{}/route-installs", mob_id.as_str())))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let installs: meerkat_contracts::wire::MobRouteInstallsResult =
            serde_json::from_slice(&body).expect("typed route-installs payload");
        assert!(installs.outstanding.is_empty());
        assert!(installs.complete);

        let response = app
            .clone()
            .oneshot(get(format!(
                "/mob/{}/members/nobody/history",
                mob_id.as_str()
            )))
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "an unclassified MemberNotFound keeps the BadRequest fallback"
        );
    }

    /// Phase 7 (T-A7): a named console principal without `List` is denied
    /// at the resolver gate and the denial renders through
    /// `ErrorCode::http_status()` — 403 with the typed BARE
    /// `{required, presented}` details, never a laundered 400 string.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn test_mob_observation_gets_render_scope_denied_as_403() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.mob_state = meerkat_mob_mcp::MobMcpState::new_in_memory_as(
            meerkat_mob::MobControlPrincipal::External(
                meerkat_core::auth::PrincipalId::new("viewer").expect("valid principal"),
            ),
        );
        let mob_id = insert_console_test_mob(&state.mob_state, "rest-console-denied").await;
        let app = router(state);

        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri(format!("/mob/{}/hosts", mob_id.as_str()))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["details"]["required"], json!("list"));
        assert_eq!(payload["details"]["presented"], json!([]));

        // This route predates the phase-7 observation GETs. It must use the
        // same projector rather than laundering a typed denial into its
        // legacy 400 fallback.
        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(format!("/mob/{}/wait-kickoff", mob_id.as_str()))
                    .header("content-type", "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["code"], json!("SCOPE_DENIED"));
        assert_eq!(payload["details"]["required"], json!("subscribe_events"));
        assert_eq!(payload["details"]["presented"], json!([]));
    }

    /// Phase 7 (T-A7): the shared REST projector pins every multi-host status
    /// and bare detail shape, preserves a route-selected fallback for
    /// unclassified `MobError`, and delegates through `MobRespawnError::Mob`.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn test_mob_rest_error_projects_all_typed_details_and_route_fallbacks() {
        use http_body_util::BodyExt;

        let scope_error = meerkat_mob::MobError::ScopeDenied(meerkat_mob::ScopeDenial {
            required: meerkat_mob::ControlScope::AdminHost,
            presented: std::collections::BTreeSet::from([meerkat_mob::ControlScope::List]),
        });
        let runtime_id =
            meerkat_mob::AgentRuntimeId::initial(meerkat_mob::AgentIdentity::from("remote-worker"));
        let cases = vec![
            (
                scope_error,
                StatusCode::FORBIDDEN,
                "SCOPE_DENIED",
                json!({"required": "admin_host", "presented": ["list"]}),
            ),
            (
                meerkat_mob::MobError::BridgeRequestTimedOut {
                    request_envelope_id: "request-1".to_string(),
                    timeout_ms: 12_000,
                },
                StatusCode::SERVICE_UNAVAILABLE,
                "HOST_UNAVAILABLE",
                json!({"timeout_ms": 12_000}),
            ),
            (
                meerkat_mob::MobError::StaleEventCursor {
                    after_cursor: 41,
                    latest_cursor: 7,
                },
                StatusCode::GONE,
                "STALE_CURSOR",
                json!({"watermark": 7, "requested": 41}),
            ),
            (
                meerkat_mob::MobError::StaleFenceToken {
                    runtime_id: runtime_id.clone(),
                    expected: meerkat_mob::FenceToken::new(2),
                    actual: meerkat_mob::FenceToken::new(1),
                },
                StatusCode::CONFLICT,
                "STALE_FENCE",
                json!({
                    "runtime_id": runtime_id.to_string(),
                    "expected": 2,
                    "actual": 1,
                }),
            ),
        ];

        for (error, expected_status, expected_code, expected_details) in cases {
            let response = mob_rest_error(&error, ApiError::BadRequest);
            assert_eq!(response.status(), expected_status, "error: {error}");
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(payload["code"], json!(expected_code), "error: {error}");
            assert_eq!(payload["details"], expected_details, "error: {error}");
        }

        let pending = meerkat_mob::MobError::RetirementInProgress {
            session_id: meerkat_core::SessionId::new(),
            stage: "runtime_binding_unregister".to_string(),
        };
        let response = mob_rest_error(&pending, ApiError::BadRequest);
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["code"], json!("SESSION_BUSY"));
        assert_eq!(
            payload["details"]["kind"],
            json!("mob_retirement_in_progress")
        );
        assert_eq!(payload["details"]["retryable"], json!(true));
        assert_eq!(payload["details"]["authority_retained"], json!(true));

        let peer_pending = meerkat_mob::MobError::MemberRetirementInProgress {
            member_id: meerkat_mob::AgentIdentity::from("peer-worker"),
            stage: "peer_retirement_reply".to_string(),
        };
        let response = mob_rest_error(&peer_pending, ApiError::BadRequest);
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["code"], json!("SESSION_BUSY"));
        assert_eq!(payload["details"]["member_id"], json!("peer-worker"));
        assert_eq!(payload["details"]["stage"], json!("peer_retirement_reply"));
        assert_eq!(payload["details"]["retryable"], json!(true));
        assert_eq!(payload["details"]["authority_retained"], json!(true));

        let unclassified =
            meerkat_mob::MobError::MemberNotFound(meerkat_mob::AgentIdentity::from("missing"));
        let response = mob_rest_error(&unclassified, ApiError::NotFound);
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["code"], json!("NOT_FOUND"));

        let auth_failure = meerkat_core::service::SessionProviderAuthFailure {
            kind: meerkat_core::AuthErrorKind::InteractiveLoginRequired,
            provider: meerkat_core::Provider::OpenAI,
            realm_id: Some(meerkat_core::RealmId::parse("project").unwrap()),
            binding_id: Some(meerkat_core::BindingId::parse("openai").unwrap()),
        };
        let auth_respawn = meerkat_mob::MobRespawnError::SpawnAfterRetireWithCause {
            identity: meerkat_mob::AgentIdentity::from("worker"),
            cause: meerkat_mob::MobError::SessionError(
                meerkat_core::SessionError::provider_auth_failure(auth_failure),
            ),
        };
        let response = mob_rest_error(&auth_respawn, ApiError::BadRequest);
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["code"], json!("BAD_REQUEST"));
        assert_eq!(payload["details"]["cause"], json!("provider_auth"));
        assert_eq!(
            payload["details"]["kind"],
            json!("interactive_login_required")
        );
        assert_eq!(payload["details"]["provider"], json!("openai"));
        assert_eq!(payload["details"]["realm_id"], json!("project"));
        assert_eq!(payload["details"]["binding_id"], json!("openai"));

        let respawn =
            meerkat_mob::MobRespawnError::Mob(meerkat_mob::MobError::BridgeRequestTimedOut {
                request_envelope_id: "respawn-request".to_string(),
                timeout_ms: 5_000,
            });
        let response = mob_rest_error(&respawn, ApiError::BadRequest);
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["code"], json!("HOST_UNAVAILABLE"));
        assert_eq!(payload["details"], json!({"timeout_ms": 5_000}));
    }

    /// `GET /workgraph/items` continues a walk from the `next_cursor` its
    /// previous page returned.
    #[tokio::test]
    async fn rest_workgraph_items_cursor_round_trip() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        async fn get(app: &axum::Router, uri: &str) -> serde_json::Value {
            let response = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("GET")
                        .uri(uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(
                status,
                StatusCode::OK,
                "GET {uri}: {}",
                String::from_utf8_lossy(&bytes)
            );
            serde_json::from_slice(&bytes).unwrap()
        }

        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let mut created = Vec::new();
        for title in ["first", "second", "third"] {
            let item = state
                .workgraph_service
                .create(meerkat::CreateWorkItemRequest {
                    title: title.to_string(),
                    ..Default::default()
                })
                .await
                .expect("seed WorkGraph item");
            created.push(item.id.to_string());
        }
        created.sort();
        let app = router(state);

        let first = get(&app, "/workgraph/items?limit=2").await;
        assert_eq!(first["truncated"], json!(true), "{first}");
        let cursor = first["next_cursor"]
            .as_str()
            .expect("a truncated page names its next cursor")
            .to_string();
        let second = get(&app, &format!("/workgraph/items?limit=2&cursor={cursor}")).await;
        assert_eq!(second["truncated"], json!(false), "{second}");
        assert!(second.get("next_cursor").is_none(), "{second}");
        let mut walked = first["items"]
            .as_array()
            .unwrap()
            .iter()
            .chain(second["items"].as_array().unwrap())
            .map(|item| item["id"].as_str().unwrap().to_string())
            .collect::<Vec<_>>();
        walked.sort();
        assert_eq!(walked, created);
    }

    /// `GET /workgraph/events` answers each event with what its store
    /// recorded beside it: `actor` for an event a caller bound by the host
    /// wrote, none for the host's own write.
    #[tokio::test]
    async fn rest_workgraph_events_answer_who_wrote_an_event() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let writer = meerkat::WorkOwnerKey::session("019e63c2-0000-7000-8000-0000000000a1")
            .expect("session key");
        state
            .workgraph_service
            .for_caller(writer.clone())
            .await
            .expect("a service value bound to the writer")
            .create(meerkat::CreateWorkItemRequest {
                title: "written by a bound caller".to_string(),
                ..Default::default()
            })
            .await
            .expect("the bound caller's create");
        state
            .workgraph_service
            .create(meerkat::CreateWorkItemRequest {
                title: "written by the host".to_string(),
                ..Default::default()
            })
            .await
            .expect("the host's create");
        let app = router(state);

        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/workgraph/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let page: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        let events = page["events"].as_array().expect("events");
        assert_eq!(events.len(), 2, "{page}");
        assert_eq!(events[0]["actor"], json!(writer), "{page}");
        assert!(events[1].get("actor").is_none(), "{page}");
        assert_eq!(page["truncated"], json!(false), "{page}");
    }

    /// `GET /workgraph/events` gives its reader none of the events of an
    /// item the reader is not given. The route reads with the server's own
    /// service value, which the host put in no audience. Nothing of a
    /// confidential item is in any member of the answer, the page's cut and
    /// its mark are of what the reader is given, and the answer is byte for
    /// byte the same when the confidential item has one event and when it
    /// has ten.
    ///
    /// The residual, stated as its own assertion at the end: an event's
    /// sequence is its place in the one ledger of the store, so the
    /// sequences of two events the reader is given are apart by the places
    /// it was not given.
    #[tokio::test]
    async fn rest_workgraph_events_give_a_reader_outside_an_audience_none_of_its_events() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        const MORE_CONFIDENTIAL_EVENTS: usize = 9;
        const CONFIDENTIAL_TITLE: &str = "the acquisition's price";

        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let finance = meerkat::WorkAudience::new("finance").expect("an audience name");
        // The host's own value over the same store: it writes the items.
        let host = state.workgraph_service.clone().with_audience_grant(
            meerkat::WorkGraphAudienceGrant::host().assigning([finance.clone()]),
        );
        // The host opts its store into named audiences before it writes one.
        meerkat::WorkGraphStore::opt_into_named_audiences(host.store().as_ref())
            .await
            .expect("the host's opt-in");
        let app = router(state);
        let retitled = |item: meerkat::WorkItem, title: String| {
            let host = host.clone();
            async move {
                let request: meerkat::UpdateWorkItemRequest = serde_json::from_value(json!({
                    "id": item.id,
                    "expected_revision": item.revision,
                    "title": title,
                }))
                .expect("update request");
                host.update(request).await.expect("the write")
            }
        };
        let read = |query: String| {
            let app = app.clone();
            async move {
                let response = app
                    .oneshot(
                        axum::http::Request::builder()
                            .method("GET")
                            .uri(format!("/workgraph/events{query}"))
                            .body(Body::empty())
                            .unwrap(),
                    )
                    .await
                    .unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                let bytes = response.into_body().collect().await.unwrap().to_bytes();
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
            }
        };
        let seqs = |page: &serde_json::Value| -> Vec<i64> {
            page["events"]
                .as_array()
                .expect("events")
                .iter()
                .map(|event| event["seq"].as_i64().expect("a sequence"))
                .collect()
        };

        let public = host
            .create(meerkat::CreateWorkItemRequest {
                title: "the quarter's plan".to_string(),
                ..Default::default()
            })
            .await
            .expect("the public item");
        let mut confidential = host
            .create_with_audience(
                meerkat::CreateWorkItemRequest {
                    title: CONFIDENTIAL_TITLE.to_string(),
                    labels: std::collections::BTreeSet::from(["price-sensitive".to_string()]),
                    ..Default::default()
                },
                finance,
            )
            .await
            .expect("the confidential item");

        // One confidential event, then ten: the same answer, byte for byte.
        let with_one = read(String::new()).await;
        for n in 0..MORE_CONFIDENTIAL_EVENTS {
            confidential =
                retitled(confidential, format!("{CONFIDENTIAL_TITLE}, revision {n}")).await;
        }
        let with_ten = read(String::new()).await;
        assert_eq!(with_one.to_string(), with_ten.to_string());

        // None of the item's events, and nothing of the item in any member.
        let own = seqs(&with_ten);
        assert_eq!(own.len(), 1, "{with_ten}");
        assert_eq!(
            with_ten["events"][0]["item_id"],
            json!(public.id),
            "{with_ten}"
        );
        let answer = with_ten.to_string();
        for told in [
            confidential.id.as_str(),
            CONFIDENTIAL_TITLE,
            "price-sensitive",
            "finance",
        ] {
            assert!(
                !answer.contains(told),
                "the answer holds {told:?}: {answer}"
            );
        }
        // Count, cut and mark are of what the reader is given.
        assert_eq!(with_ten["truncated"], json!(false), "{with_ten}");
        assert!(with_ten.get("next_after_seq").is_none(), "{with_ten}");
        assert_eq!(
            with_ten["event_high_water_mark"],
            json!(own[0]),
            "{with_ten}"
        );

        // The reader's next event: its page is cut and continued over its
        // own events alone.
        retitled(public, "the quarter's plan, revised".to_string()).await;
        let first = read("?limit=1".to_string()).await;
        assert_eq!(seqs(&first), vec![own[0]], "{first}");
        assert_eq!(first["truncated"], json!(true), "{first}");
        assert_eq!(first["next_after_seq"], json!(own[0]), "{first}");
        let second = read(format!("?after_seq={}&limit=1", own[0])).await;
        let later = seqs(&second);
        assert_eq!(later.len(), 1, "{second}");
        assert_eq!(second["truncated"], json!(false), "{second}");
        assert_eq!(second["event_high_water_mark"], json!(later[0]), "{second}");
        assert!(
            !second.to_string().contains(confidential.id.as_str()),
            "{second}"
        );

        // THE RESIDUAL. The reader's two events are apart by the places of
        // the events it was not given: one confidential create and the
        // writes after it. This is what a sequence still tells; a feed that
        // gives a reader no place in the ledger turns exactly this
        // assertion.
        let withheld = i64::try_from(1 + MORE_CONFIDENTIAL_EVENTS).expect("a count");
        assert_eq!(later[0] - own[0] - 1, withheld);
    }

    #[tokio::test]
    async fn test_workgraph_rest_routes_are_read_only() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let item = state
            .workgraph_service
            .create(meerkat::CreateWorkItemRequest {
                realm_id: None,
                namespace: None,
                title: "observe me".to_string(),
                description: None,
                priority: Default::default(),
                completion_policy: Default::default(),
                failed_child_join_policy: Default::default(),
                cancelled_child_join_policy: Default::default(),
                labels: Default::default(),
                due_at: None,
                not_before: None,
                snoozed_until: None,
                external_refs: Vec::new(),
                evidence_refs: Vec::new(),
                status: None,
            })
            .await
            .expect("seed WorkGraph item");
        let app = router(state);

        for descriptor in meerkat::workgraph_rest_path_catalog() {
            if descriptor
                .operations
                .iter()
                .any(|operation| operation.method != "get")
            {
                continue;
            }
            let uri = match descriptor.route {
                meerkat::WorkGraphRestRoute::Item => {
                    descriptor.path.replace("{id}", item.id.as_str())
                }
                _ => descriptor.path.to_string(),
            };
            let response = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("GET")
                        .uri(uri.as_str())
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "GET {uri}");
            if matches!(
                descriptor.route,
                meerkat::WorkGraphRestRoute::Items
                    | meerkat::WorkGraphRestRoute::Ready
                    | meerkat::WorkGraphRestRoute::Snapshot
            ) {
                // The one open item, uncut: each page says so.
                let body = response.into_body().collect().await.unwrap().to_bytes();
                let page: serde_json::Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(page["total_items"], json!(1), "GET {uri}: {page}");
                assert_eq!(page["truncated"], json!(false), "GET {uri}: {page}");
            }
        }

        let events_path = meerkat::workgraph_rest_path_catalog()
            .iter()
            .find(|descriptor| descriptor.route == meerkat::WorkGraphRestRoute::Events)
            .expect("WorkGraph events route")
            .path;
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri(format!("{events_path}?all_namespaces=true"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        for (method, uri) in [
            ("POST", "/workgraph/items"),
            ("POST", "/workgraph/claim"),
            ("POST", "/workgraph/release"),
            ("PATCH", "/workgraph/items"),
            ("POST", "/workgraph/close"),
            ("POST", "/workgraph/link"),
            ("POST", "/workgraph/evidence"),
        ] {
            let response = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method(method)
                        .uri(uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert!(
                matches!(
                    response.status(),
                    StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
                ),
                "{method} {uri} must not expose a WorkGraph mutation route; got {}",
                response.status()
            );
        }
    }

    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn test_archive_session_route_missing_without_retained_mob_cleanup_returns_not_found() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_id = create_deferred_rest_runtime_session(&state).await;
        let app = router(state);
        let uri = format!("/sessions/{session_id}");

        let first = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(uri.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(first.status(), StatusCode::OK);

        let retry = app
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(uri.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let retry_status = retry.status();
        let body = retry.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            retry_status,
            StatusCode::NOT_FOUND,
            "stale REST archive without retained mob cleanup must remain NotFound: {payload}"
        );
        assert!(
            payload["error"]
                .as_str()
                .is_some_and(|message| message.contains("Session not found")),
            "not found response should explain the missing session: {payload}"
        );
    }

    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn test_archive_session_route_surfaces_incomplete_mob_cleanup_data() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_id = create_deferred_rest_runtime_session(&state).await;
        let (mob_id, events) = insert_rest_archive_partial_destroy_mob_with_events(
            &state.mob_state,
            &session_id.to_string(),
        )
        .await;
        let mob_state = Arc::clone(&state.mob_state);
        let app = router(state);
        let uri = format!("/sessions/{session_id}");

        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(uri.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["code"], "mob_destroy_incomplete");
        let details = &payload["details"];
        assert_eq!(details["code"], "mob_destroy_incomplete");
        assert_eq!(details["retryable"], true);
        assert!(
            details["destroy_report"]["errors"]
                .as_array()
                .is_some_and(|errors| !errors.is_empty()),
            "archive error should carry the incomplete destroy report: {payload}"
        );
        assert!(
            mob_state.handle_for(&mob_id).await.is_ok(),
            "incomplete REST archive cleanup must retain the mob retry anchor"
        );

        let retry_response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(uri.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(retry_response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let retry_body = retry_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let retry_payload: serde_json::Value = serde_json::from_slice(&retry_body).unwrap();
        assert_eq!(
            retry_payload["code"], "mob_destroy_incomplete",
            "REST archive retry must report retained cleanup state, not session not found: {retry_payload}"
        );
        assert_eq!(
            retry_payload["details"]["retryable"], true,
            "REST archive retry should keep typed retryable incomplete data: {retry_payload}"
        );
        assert!(
            mob_state.handle_for(&mob_id).await.is_ok(),
            "incomplete REST archive retry must still retain the mob retry anchor"
        );

        events.allow_clear();
        let complete_retry_response = app
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(uri.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        // Ask 21b: the retry that finally completes the retained cleanup is
        // THIS caller's archive converging — it reports success. (The old
        // AlreadyArchived -> 404 mapping left the runtime session registered
        // forever, the exact never-run-member retiring strand.)
        let complete_status = complete_retry_response.status();
        let complete_body = complete_retry_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let complete_payload: serde_json::Value = serde_json::from_slice(&complete_body).unwrap();
        assert_eq!(
            complete_status,
            StatusCode::OK,
            "the completing REST archive retry must report success, not NotFound: {complete_payload}"
        );
        assert_eq!(complete_payload["archived"], true);
        assert!(
            mob_state.handle_for(&mob_id).await.is_err(),
            "the completing REST archive retry must remove the mob retry anchor"
        );
    }

    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn test_archive_session_route_does_not_mask_mob_member_archive_failure_with_child_cleanup()
     {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let (mob_state, archive_failures) =
            meerkat_mob_mcp::MobMcpState::new_in_memory_with_archive_failure_control();
        state.mob_state = mob_state.clone();
        let (_parent_mob_id, member_session_id) = insert_rest_archive_live_member(&mob_state).await;
        archive_failures
            .fail_archive(
                member_session_id.clone(),
                "forced REST mob archive failure after retire event",
            )
            .await;
        let member_session_key = member_session_id.to_string();
        let (child_mob_id, child_events) =
            insert_rest_archive_partial_destroy_mob_with_events(&mob_state, &member_session_key)
                .await;
        child_events.allow_clear();
        let app = router(state);
        let uri = format!("/sessions/{member_session_key}");

        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(uri.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(
            response.status(),
            StatusCode::INTERNAL_SERVER_ERROR,
            "REST archive must not success-classify a failed parent mob-member archive"
        );
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            payload["error"].as_str().is_some_and(|message| {
                message.contains("forced REST mob archive failure after retire event")
            }),
            "REST archive should surface the parent bridge-session archive failure: {payload}"
        );
        assert!(
            mob_state
                .session_service()
                .has_live_session(&member_session_id)
                .await
                .expect("check failed parent bridge session"),
            "failed ArchiveSession must retain the parent bridge session retry anchor"
        );
        assert!(
            mob_state.handle_for(&child_mob_id).await.is_ok(),
            "child cleanup must not be run as a success fallback while parent archive failed"
        );

        archive_failures
            .clear_archive_failure(&member_session_id)
            .await;
        let retry_response = app
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(uri.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            retry_response.status(),
            StatusCode::OK,
            "REST archive retry should complete after parent archive failure clears"
        );
        assert!(
            !mob_state
                .session_service()
                .has_live_session(&member_session_id)
                .await
                .expect("check retried parent bridge session"),
            "successful retry must archive the parent bridge session"
        );
        assert!(
            mob_state.handle_for(&child_mob_id).await.is_err(),
            "successful retry must remove the child cleanup retry anchor"
        );
    }

    /// The fault an armed [`ArmedFaultConfigStore`] answers its reads with.
    #[cfg(feature = "mob")]
    const FAILED_TURN_START_CONFIG_FAULT: &str =
        "the realm config cannot be read at this turn's start";

    /// A config store that serves `inner` until it is armed. An armed read
    /// is refused with [`FAILED_TURN_START_CONFIG_FAULT`].
    #[cfg(feature = "mob")]
    struct ArmedFaultConfigStore {
        inner: Arc<dyn ConfigStore>,
        armed: AtomicBool,
    }

    #[cfg(feature = "mob")]
    #[async_trait]
    impl ConfigStore for ArmedFaultConfigStore {
        async fn get(&self) -> Result<Config, meerkat_core::ConfigError> {
            if self.armed.load(AtomicOrdering::SeqCst) {
                return Err(meerkat_core::ConfigError::Validation(
                    FAILED_TURN_START_CONFIG_FAULT.to_string(),
                ));
            }
            self.inner.get().await
        }

        async fn set(&self, config: Config) -> Result<(), meerkat_core::ConfigError> {
            self.inner.set(config).await
        }

        async fn patch(&self, delta: ConfigDelta) -> Result<Config, meerkat_core::ConfigError> {
            self.inner.patch(delta).await
        }

        fn metadata(&self) -> Option<meerkat_core::ConfigStoreMetadata> {
            self.inner.metadata()
        }

        async fn set_held(
            &self,
            guard: &meerkat_core::AdmissionGuard,
            config: Config,
        ) -> Result<(), meerkat_core::ConfigError> {
            self.inner.set_held(guard, config).await
        }

        async fn patch_held(
            &self,
            guard: &meerkat_core::AdmissionGuard,
            delta: ConfigDelta,
        ) -> Result<Config, meerkat_core::ConfigError> {
            self.inner.patch_held(guard, delta).await
        }
    }

    /// The definition of the child mob a [`RestSessionWithOwnedMobs`] owns:
    /// one turn-driven `worker` profile. The mob id is unique per owner
    /// session, because a mob's supervisor registers under its mob id in the
    /// process-wide in-process comms registry.
    #[cfg(feature = "mob")]
    fn rest_owned_child_mob_definition(owner: &SessionId) -> meerkat_mob::MobDefinition {
        let mut definition = meerkat_mob::MobDefinition::explicit(meerkat_mob::MobId::from(
            format!("rest-owned-child-mob-{owner}"),
        ));
        definition.profiles.insert(
            meerkat_mob::ProfileName::from("worker"),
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
                tools: meerkat_mob::ToolConfig::default(),
                peer_description: "worker".to_string(),
                external_addressable: false,
                backend: None,
                runtime_mode: meerkat_mob::MobRuntimeMode::TurnDriven,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            })),
        );
        definition
    }

    /// A live REST session whose turns ran, which owns a child mob (destroyed
    /// when its owner is archived, as a mob an agent creates is) and holds
    /// its implicit mob.
    ///
    /// The session's runtime executor keeps the context it was attached
    /// with. It is attached from a copy of the server state whose config
    /// runtime reads through `config_fault`, while the continue handler
    /// keeps the server's own. A continue made while the fault is armed
    /// therefore passes every check the handler makes before it admits the
    /// input, and fails where the executor's apply reads the realm config,
    /// before the agent runs.
    #[cfg(feature = "mob")]
    struct RestSessionWithOwnedMobs {
        _temp: TempDir,
        state: AppState,
        session_id: SessionId,
        child_mob: meerkat_mob::MobId,
        implicit_mob: meerkat_mob::MobId,
        config_fault: Arc<ArmedFaultConfigStore>,
        llm_calls: Arc<tokio::sync::watch::Sender<usize>>,
    }

    #[cfg(feature = "mob")]
    impl RestSessionWithOwnedMobs {
        async fn live() -> Self {
            let temp = TempDir::new().unwrap();
            let mut state = AppState::load_from(temp.path().to_path_buf())
                .await
                .unwrap();
            // The mock counts each model request and returns its permit
            // after use, so the one permit serves every request unheld.
            let llm_calls = Arc::new(tokio::sync::watch::channel(0).0);
            state.llm_client_override = Some(Arc::new(BlockingMockLlmClient {
                calls: Arc::clone(&llm_calls),
                release: Arc::new(tokio::sync::Semaphore::new(1)),
            }));
            let config_fault = Arc::new(ArmedFaultConfigStore {
                inner: Arc::clone(&state.config_store),
                armed: AtomicBool::new(false),
            });
            let mut executor_state = state.clone();
            executor_state.config_runtime = Arc::new(meerkat_core::ConfigRuntime::new(
                Arc::clone(&config_fault) as Arc<dyn ConfigStore>,
                temp.path().join("failed-turn-start-config-state.json"),
            ));
            let session_id = create_completed_rest_runtime_session(&executor_state).await;

            let child_mob = state
                .mob_state
                .mob_create_definition_with_owner_bridge_session(
                    rest_owned_child_mob_definition(&session_id),
                    session_id.clone(),
                    true,
                    false,
                )
                .await
                .expect("create a child mob the session owns");
            let implicit_mob = state
                .mob_state
                .get_or_create_implicit_mob_for_bridge_session(
                    &session_id.to_string(),
                    &resolved_default_model(&state).await,
                )
                .await
                .expect("the session's implicit mob");
            let session = Self {
                _temp: temp,
                state,
                session_id,
                child_mob,
                implicit_mob,
                config_fault,
                llm_calls,
            };

            // A plain continue: the attached executor applies the session's
            // turns, and a turn that runs costs the session neither mob.
            let plain = session.continue_turn("a plain turn").await;
            assert!(
                matches!(plain, RequestTerminal::Publish(Ok(_))),
                "a plain turn runs before any turn fails: {plain:?}"
            );
            assert_eq!(
                (
                    session.child_mob_kept().await,
                    session.implicit_mob_kept().await,
                    session.stored_and_not_archived().await,
                ),
                (true, true, true),
                "(child mob, implicit mob, stored session) before any turn fails"
            );
            session
        }

        /// One plain continue of the session through the continue handler's
        /// body, with the handler's own answer.
        async fn continue_turn(
            &self,
            prompt: &str,
        ) -> RequestTerminal<Result<Json<SessionResponse>, ApiError>> {
            let session_id = self.session_id.to_string();
            Box::pin(continue_session_inner(
                &self.state,
                &session_id,
                ContinueSessionRequest {
                    injected_context: None,
                    transient_turn_context: None,
                    session_id: session_id.clone(),
                    prompt: ContentInput::Text(prompt.to_string()),
                    system_prompt: None,
                    output_schema: None,
                    structured_output_retries: None,
                    reasoning_effort: None,
                    keep_alive: None,
                    comms_name: None,
                    peer_meta: None,
                    verbose: false,
                    model: None,
                    provider: None,
                    auth_binding: None,
                    max_tokens: None,
                    hooks_override: None,
                    enable_web_search: None,
                    skill_refs: None,
                    turn_tool_overlay: None,
                    additional_instructions: None,
                },
                None,
            ))
            .await
        }

        /// The model requests the session's turns have made.
        fn model_requests(&self) -> usize {
            *self.llm_calls.borrow()
        }

        /// Whether the child mob the session owns is still there.
        async fn child_mob_kept(&self) -> bool {
            self.state
                .mob_state
                .handle_for(&self.child_mob)
                .await
                .is_ok()
        }

        /// Whether the session's implicit mob is still the one it held.
        async fn implicit_mob_kept(&self) -> bool {
            self.state
                .mob_state
                .find_implicit_mob_for_bridge_session(&self.session_id.to_string())
                .await
                == Some(self.implicit_mob.clone())
        }

        /// Whether the session is stored and not archived: the body-free
        /// read the completion cleanup itself makes.
        async fn stored_and_not_archived(&self) -> bool {
            matches!(
                committed_source_archived(&self.state.session_service, &self.session_id).await,
                Ok(Some(false))
            )
        }
    }

    /// A turn whose apply fails at its start, after its input was admitted,
    /// is that one turn failed and no archive of the session. The session's
    /// executor cannot read the realm config where it validates the turn, so
    /// the apply fails before the agent runs. The session keeps the child mob
    /// it owns and its implicit mob, stays stored and not archived, and runs
    /// its next turn. The child mob holds no member here: that a mob's
    /// members and their sessions stay is measured by the JSON-RPC rows.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn a_failed_turn_start_keeps_the_mobs_a_rest_session_owns() {
        let session = RestSessionWithOwnedMobs::live().await;
        let requests_before = session.model_requests();

        session
            .config_fault
            .armed
            .store(true, AtomicOrdering::SeqCst);
        let failed = session.continue_turn("a turn whose start fails").await;
        session
            .config_fault
            .armed
            .store(false, AtomicOrdering::SeqCst);

        // The handler answers a continue it refuses before admission without
        // publishing. A published `TURN_ABANDONED` whose error is a
        // `runtime_apply_failure` is the completion of an admitted input
        // whose apply failed, here on the armed config read.
        match &failed {
            RequestTerminal::Publish(Err(ApiError::InternalWithData { code, details, .. })) => {
                assert_eq!(code.as_str(), "TURN_ABANDONED", "{failed:?}");
                assert_eq!(
                    details["error"]["kind"], "runtime_apply_failure",
                    "{failed:?}"
                );
                assert!(
                    details.to_string().contains(FAILED_TURN_START_CONFIG_FAULT),
                    "the turn failed on the armed config read: {failed:?}"
                );
            }
            other => panic!(
                "the turn is admitted and its apply fails at its start, but it was answered \
                 {other:?}"
            ),
        }
        assert_eq!(
            session.model_requests(),
            requests_before,
            "the failed turn made no model request"
        );

        assert_eq!(
            (
                session.child_mob_kept().await,
                session.implicit_mob_kept().await,
            ),
            (true, true),
            "(child mob, implicit mob) after the failed turn start, which is no archive of the \
             session"
        );
        assert!(
            session.stored_and_not_archived().await,
            "the session is still stored, and not archived, after the failed turn start"
        );
        let next = session.continue_turn("the next turn").await;
        assert!(
            matches!(next, RequestTerminal::Publish(Ok(_))),
            "the session's next turn runs: {next:?}"
        );
        assert!(
            session.model_requests() > requests_before,
            "the next turn reached the model"
        );
    }

    /// The guard of the row above: archiving the session through the archive
    /// route still destroys the child mob it owns and its implicit mob.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn an_archive_still_destroys_the_mobs_a_rest_session_owns() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let session = RestSessionWithOwnedMobs::live().await;

        let response = router(session.state.clone())
            .oneshot(
                axum::http::Request::builder()
                    .method("DELETE")
                    .uri(format!("/sessions/{}", session.session_id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        assert_eq!(status, StatusCode::OK, "the archive answers: {payload}");
        assert_eq!(payload["archived"], true, "{payload}");

        assert_eq!(
            (
                session.child_mob_kept().await,
                session.implicit_mob_kept().await,
                session.stored_and_not_archived().await,
            ),
            (false, false, false),
            "(child mob, implicit mob, stored and not archived session) after the archive"
        );
    }

    /// The input of `session_id` that is admitted and queued, not yet
    /// running, other than the inputs in `ahead`. The bound is only a failure
    /// backstop.
    async fn wait_for_rest_queued_input(
        state: &AppState,
        session_id: &SessionId,
        ahead: &[meerkat_core::lifecycle::InputId],
    ) -> meerkat_core::lifecycle::InputId {
        for _ in 0..3000 {
            let active_inputs = state
                .runtime_adapter
                .list_active_inputs(session_id)
                .await
                .unwrap_or_default();
            for input_id in active_inputs {
                if ahead.contains(&input_id) {
                    continue;
                }
                let queued = matches!(
                    state
                        .runtime_adapter
                        .input_state(session_id, &input_id)
                        .await,
                    Ok(Some(stored))
                        if stored.seed.phase == meerkat_runtime::InputLifecycleState::Queued
                );
                if queued {
                    return input_id;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("no further input of {session_id} was admitted and left queued");
    }

    /// Wait until `session_id` has no active input left: every input it
    /// admitted has ended. The bound is only a failure backstop.
    #[cfg(feature = "mob")]
    async fn wait_for_rest_inputs_to_end(state: &AppState, session_id: &SessionId) {
        for _ in 0..3000 {
            let ended = matches!(
                state.runtime_adapter.list_active_inputs(session_id).await,
                Ok(active_inputs) if active_inputs.is_empty()
            );
            if ended {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the inputs of {session_id} did not end");
    }

    /// A caller's cancel of a request whose input is still queued is that one
    /// request cancelled and no archive of the session. A turn is held at the
    /// model, a second tracked `POST /sessions/{id}/messages` is admitted to
    /// the runtime and queued behind it, and `POST /requests/{id}/cancel`
    /// cancels it: the real route, by the request's id, whose cancel action
    /// abandons the request's exact queued input. That input ends as a
    /// runtime termination, and the request's completion cleanup answers
    /// that outcome by keeping the session's runtime, which still serves.
    /// The session keeps the child mob it owns and its implicit mob, stays
    /// stored and not archived, and runs its next turn.
    ///
    /// The completion cleanup takes the session's runtime registration lock
    /// first. The row holds that lock from before the cancel until the turn
    /// ahead of the queued request has ended, so the cleanup runs on a
    /// runtime with no turn in flight: the row measures what the cleanup
    /// does to the session's mobs and its runtime. The row below measures
    /// what becomes of a turn that is still running when the cleanup runs.
    /// That turn's own answer is not asserted here.
    ///
    /// The fixture's model never holds a turn, so the row first unloads the
    /// session (its live session and its runtime registration, as for a
    /// stored session nothing serves) and continues it through a copy of the
    /// server state whose model waits on a gate the row holds: the continue
    /// attaches the session again with that model.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn a_cancelled_queued_request_keeps_the_mobs_a_rest_session_owns() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        // Bounds a failure only; the passing path never waits for it.
        const FAILURE_BOUND: std::time::Duration = std::time::Duration::from_mins(1);
        const CANCELLED_REQUEST: &str = "cancelled-queued-request";

        let session = RestSessionWithOwnedMobs::live().await;
        let session_id = session.session_id.clone();

        session
            .state
            .session_service
            .discard_live_session(&session_id)
            .await
            .expect("discard the live session");
        unregister_rest_runtime_session_until_terminal_for_test(&session.state, &session_id).await;
        let model_gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut state = session.state.clone();
        state.llm_client_override = Some(Arc::new(BlockingMockLlmClient {
            calls: Arc::clone(&session.llm_calls),
            release: Arc::clone(&model_gate),
        }));
        let requests_before = session.model_requests();

        // The turn ahead: it attaches the session again and is held at the
        // model.
        let running = spawn_tracked_rest_continue(
            &state,
            &session_id,
            "turn-ahead-of-the-cancelled-request",
            "the running turn",
        );
        wait_for_rest_llm_calls(
            &session.llm_calls,
            requests_before + 1,
            "the running turn reaches the model",
        )
        .await;
        let ahead = state
            .runtime_adapter
            .list_active_inputs(&session_id)
            .await
            .expect("the running turn's inputs");
        assert!(
            !ahead.is_empty(),
            "the running turn's input is an active input of the session"
        );

        // The request under test: admitted to the runtime, its input queued
        // behind the running turn.
        let cancelled =
            spawn_tracked_rest_continue(&state, &session_id, CANCELLED_REQUEST, "the queued turn");
        let queued_input = wait_for_rest_queued_input(&state, &session_id, &ahead).await;
        // The request's handler holds this lock until it has admitted its
        // input, installed its cancel action and attached its completion
        // cleanup. From here both requests' completion cleanups wait for it.
        let registration_lock = rest_runtime_registration_lock(&state, &session_id);
        let registration_guard = registration_lock.mutex().lock().await;
        assert_eq!(
            (
                session.child_mob_kept().await,
                session.implicit_mob_kept().await,
                session.stored_and_not_archived().await,
            ),
            (true, true, true),
            "(child mob, implicit mob, stored session) while the request is queued, before its \
             cancel"
        );

        let response = tokio::time::timeout(
            FAILURE_BOUND,
            router(state.clone()).oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(format!("/requests/{CANCELLED_REQUEST}/cancel"))
                    .body(Body::empty())
                    .unwrap(),
            ),
        )
        .await
        .expect("the cancel of a queued request does not wait for the running turn")
        .unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        assert_eq!(status, StatusCode::OK, "the cancel answers: {payload}");
        assert_eq!(payload["cancelled"], true, "{payload}");
        let active_after_cancel = state
            .runtime_adapter
            .list_active_inputs(&session_id)
            .await
            .expect("the session's inputs after the cancel");
        assert!(
            !active_after_cancel.contains(&queued_input),
            "the cancel ended the request's exact queued input: {active_after_cancel:?}"
        );

        // The running turn ends on its own, then the cleanups run.
        model_gate.add_permits(1);
        wait_for_rest_inputs_to_end(&state, &session_id).await;
        drop(registration_guard);
        drop(registration_lock);

        let (cancelled_status, cancelled_body) = tokio::time::timeout(FAILURE_BOUND, cancelled)
            .await
            .expect("the cancelled request is answered")
            .expect("cancelled request task");
        assert_eq!(
            cancelled_status,
            StatusCode::from_u16(499).expect("499 is a valid status"),
            "{cancelled_body}"
        );
        assert_eq!(
            cancelled_body["code"], "REQUEST_CANCELLED",
            "{cancelled_body}"
        );
        let _running_answer = tokio::time::timeout(FAILURE_BOUND, running)
            .await
            .expect("the running turn's request is answered")
            .expect("running turn task");
        assert_eq!(
            session.model_requests(),
            requests_before + 1,
            "only the running turn reached the model: the cancelled request never ran"
        );
        // The cleanup under test ran to its end: the cancelled input's
        // outcome kept the session's runtime, which serves on.
        assert!(
            state.runtime_adapter.contains_session(&session_id).await,
            "the cancelled request's completion cleanup kept the session's runtime"
        );

        assert_eq!(
            (
                session.child_mob_kept().await,
                session.implicit_mob_kept().await,
            ),
            (true, true),
            "(child mob, implicit mob) after the cancelled queued request, which is no archive \
             of the session"
        );
        assert!(
            session.stored_and_not_archived().await,
            "the session is still stored, and not archived, after the cancelled queued request"
        );
        // The kept runtime still calls the gated model: its next requests
        // are served.
        model_gate.add_permits(64);
        let next = session.continue_turn("the next turn").await;
        assert!(
            matches!(next, RequestTerminal::Publish(Ok(_))),
            "the session's next turn runs: {next:?}"
        );
        assert!(
            session.model_requests() > requests_before + 1,
            "the next turn reached the model"
        );
    }

    /// A caller's cancel of a request whose input is queued behind a running
    /// turn ends that one request and nothing else. Set up as the row above,
    /// but without holding the registration lock: the running turn is still
    /// held at the model when the queued request is cancelled and its
    /// completion cleanup runs. The running turn then completes and its
    /// request is answered its result, the session's runtime stays
    /// registered, the session keeps its mobs and stays stored, and its next
    /// turn runs.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn a_cancelled_queued_request_leaves_the_running_turn_of_a_rest_session() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        // Bounds a failure only; the passing path never waits for it.
        const FAILURE_BOUND: std::time::Duration = std::time::Duration::from_mins(1);
        const CANCELLED_REQUEST: &str = "cancelled-request-behind-a-running-turn";

        let session = RestSessionWithOwnedMobs::live().await;
        let session_id = session.session_id.clone();

        session
            .state
            .session_service
            .discard_live_session(&session_id)
            .await
            .expect("discard the live session");
        unregister_rest_runtime_session_until_terminal_for_test(&session.state, &session_id).await;
        let model_gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut state = session.state.clone();
        state.llm_client_override = Some(Arc::new(BlockingMockLlmClient {
            calls: Arc::clone(&session.llm_calls),
            release: Arc::clone(&model_gate),
        }));
        let requests_before = session.model_requests();

        // The running turn: it attaches the session again and is held at the
        // model.
        let running = spawn_tracked_rest_continue(
            &state,
            &session_id,
            "running-turn-ahead-of-the-cancelled-request",
            "the running turn",
        );
        wait_for_rest_llm_calls(
            &session.llm_calls,
            requests_before + 1,
            "the running turn reaches the model",
        )
        .await;
        let ahead = state
            .runtime_adapter
            .list_active_inputs(&session_id)
            .await
            .expect("the running turn's inputs");
        assert!(
            !ahead.is_empty(),
            "the running turn's input is an active input of the session"
        );

        // The request under test: admitted to the runtime, its input queued
        // behind the running turn. Its handler holds the registration lock
        // until it has installed its cancel action and attached its
        // completion cleanup: taking the lock once waits for that.
        let cancelled =
            spawn_tracked_rest_continue(&state, &session_id, CANCELLED_REQUEST, "the queued turn");
        let _queued_input = wait_for_rest_queued_input(&state, &session_id, &ahead).await;
        {
            let registration_lock = rest_runtime_registration_lock(&state, &session_id);
            drop(registration_lock.mutex().lock().await);
        }

        let response = tokio::time::timeout(
            FAILURE_BOUND,
            router(state.clone()).oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(format!("/requests/{CANCELLED_REQUEST}/cancel"))
                    .body(Body::empty())
                    .unwrap(),
            ),
        )
        .await
        .expect("the cancel of a queued request does not wait for the running turn")
        .unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        assert_eq!(status, StatusCode::OK, "the cancel answers: {payload}");
        assert_eq!(payload["cancelled"], true, "{payload}");
        // The cancelled request is answered while the running turn is still
        // held at the model. If it is not, the row lets the model answer so
        // that both requests end, and says so.
        let mut cancelled = cancelled;
        let answered_while_the_turn_runs =
            tokio::time::timeout(std::time::Duration::from_secs(5), &mut cancelled).await;
        let cancelled_before_the_turn_ended = answered_while_the_turn_runs.is_ok();
        // The model answers now, and every later model request is served.
        model_gate.add_permits(64);
        let (cancelled_status, cancelled_body) = match answered_while_the_turn_runs {
            Ok(answered) => answered.expect("cancelled request task"),
            Err(_) => tokio::time::timeout(FAILURE_BOUND, cancelled)
                .await
                .expect("the cancelled request is answered")
                .expect("cancelled request task"),
        };
        let (running_status, running_body) = tokio::time::timeout(FAILURE_BOUND, running)
            .await
            .expect("the running turn's request is answered")
            .expect("running turn task");
        let mut registered = true;
        for _ in 0..40 {
            registered = state.runtime_adapter.contains_session(&session_id).await;
            if !registered {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert_eq!(
            (
                cancelled_before_the_turn_ended,
                cancelled_status,
                running_status,
                registered,
                session.child_mob_kept().await,
                session.implicit_mob_kept().await,
                session.stored_and_not_archived().await,
            ),
            (
                true,
                StatusCode::from_u16(499).expect("499 is a valid status"),
                StatusCode::OK,
                true,
                true,
                true,
                true
            ),
            "(the cancelled request answered while the turn ahead of it still runs, its answer, \
             the running turn's answer, the session's runtime registered, child mob, implicit \
             mob, stored session) after the queued request was cancelled; the cancelled request \
             was answered {cancelled_body}, the running turn {running_body}"
        );
        let next = session.continue_turn("the next turn").await;
        assert!(
            matches!(next, RequestTerminal::Publish(Ok(_))),
            "the session's next turn runs: {next:?}"
        );
    }

    /// The server's ordinary stop with a request still queued ends nothing
    /// the session owns. A turn is held at the model and a second tracked
    /// `POST /sessions/{id}/messages` is admitted to the runtime and queued
    /// behind it, as in the row above, and nothing is cancelled. The stop is
    /// the server's own at its shutdown signal: schedule delivery stops and
    /// every runtime registration is unregistered with the runtime's
    /// graceful disposition, which requeues on this stored realm. The model
    /// is never released before the stop. The queued request is answered as
    /// kept for the session's next start (`409` `SESSION_NOT_RUNNING`, kind
    /// `requeued_across_stop`), the stop leaves no runtime registration, no
    /// further model request is made, and the session keeps the child mob it
    /// owns and its implicit mob and stays stored and not archived.
    ///
    /// The running turn's request is answered by the stop too. Whether its
    /// run is kept suspended for the next start or ended is the runtime
    /// stop's decision per run, so its answer is reported in the messages
    /// below and not asserted.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn an_ordinary_stop_with_a_queued_request_keeps_the_mobs_a_rest_session_owns() {
        // Bounds a failure only; the passing path never waits for it.
        const FAILURE_BOUND: std::time::Duration = std::time::Duration::from_mins(1);

        let session = RestSessionWithOwnedMobs::live().await;
        let session_id = session.session_id.clone();

        // The fixture's model never holds a turn: unload the session and
        // continue it through a copy of the server state whose model waits
        // on a gate the row holds, which attaches the session again.
        session
            .state
            .session_service
            .discard_live_session(&session_id)
            .await
            .expect("discard the live session");
        unregister_rest_runtime_session_until_terminal_for_test(&session.state, &session_id).await;
        let model_gate = Arc::new(tokio::sync::Semaphore::new(0));
        let mut state = session.state.clone();
        state.llm_client_override = Some(Arc::new(BlockingMockLlmClient {
            calls: Arc::clone(&session.llm_calls),
            release: Arc::clone(&model_gate),
        }));
        let requests_before = session.model_requests();
        assert!(
            state.runtime_adapter.has_runtime_persistence(),
            "the runtime has a persistence store, so its graceful stop requeues"
        );

        // The turn ahead: held at the model.
        let running = spawn_tracked_rest_continue(
            &state,
            &session_id,
            "turn-running-at-the-ordinary-stop",
            "the running turn",
        );
        wait_for_rest_llm_calls(
            &session.llm_calls,
            requests_before + 1,
            "the running turn reaches the model",
        )
        .await;
        let ahead = state
            .runtime_adapter
            .list_active_inputs(&session_id)
            .await
            .expect("the running turn's inputs");
        assert!(
            !ahead.is_empty(),
            "the running turn's input is an active input of the session"
        );

        // The queued request: admitted to the runtime, its input queued
        // behind the running turn.
        let queued = spawn_tracked_rest_continue(
            &state,
            &session_id,
            "request-queued-at-the-ordinary-stop",
            "the queued turn",
        );
        wait_for_rest_queued_input(&state, &session_id, &ahead).await;
        assert_eq!(
            (
                session.child_mob_kept().await,
                session.implicit_mob_kept().await,
                session.stored_and_not_archived().await,
            ),
            (true, true, true),
            "(child mob, implicit mob, stored session) while the request is queued, before the \
             stop"
        );

        // The server's stop at its shutdown signal, before its HTTP drain.
        // The model gate is still held: the stop does not wait for the turn.
        state.shutdown_schedule_host().await;
        tokio::time::timeout(
            FAILURE_BOUND,
            crate::unregister_runtime_sessions_for_shutdown(&state),
        )
        .await
        .expect("the stop does not wait for the turn held at the model");
        let (queued_status, queued_body) = tokio::time::timeout(FAILURE_BOUND, queued)
            .await
            .expect("the queued request is answered by the stop")
            .expect("queued request task");
        let (running_status, running_body) = tokio::time::timeout(FAILURE_BOUND, running)
            .await
            .expect("the running turn's request is answered by the stop")
            .expect("running turn task");
        // After the drain the server unregisters once more, for a session
        // registered meanwhile. It then cancels the requests still tracked:
        // none is left here, and the row cancels nothing.
        crate::unregister_runtime_sessions_for_shutdown(&state).await;

        assert_eq!(
            queued_status,
            StatusCode::CONFLICT,
            "the queued request is kept across the stop, not ended: {queued_body}; the running \
             turn's request was answered {running_status} {running_body}"
        );
        assert_eq!(queued_body["code"], "SESSION_NOT_RUNNING", "{queued_body}");
        assert_eq!(
            queued_body["details"]["kind"], "requeued_across_stop",
            "{queued_body}"
        );
        assert!(
            !state.runtime_adapter.contains_session(&session_id).await,
            "the stop unregistered the session's runtime"
        );
        assert_eq!(
            session.model_requests(),
            requests_before + 1,
            "only the running turn reached the model: nothing ran after the stop"
        );

        assert_eq!(
            (
                session.child_mob_kept().await,
                session.implicit_mob_kept().await,
            ),
            (true, true),
            "(child mob, implicit mob) after the ordinary stop, which is no archive of the \
             session; the running turn's request was answered {running_status} {running_body}"
        );
        assert!(
            session.stored_and_not_archived().await,
            "the session is still stored, and not archived, after the ordinary stop"
        );

        // Released only now, so that nothing still waiting on the model
        // outlives the row.
        model_gate.add_permits(1);
    }

    #[test]
    fn test_create_session_request_rejects_reserved_surface_metadata_keys() {
        let app_context = serde_json::json!({
            "meerkat.runtime_id": "spoof"
        });
        let result = validate_public_surface_metadata(None, Some(&app_context));

        assert!(result.is_err());
        match result.unwrap_err() {
            ApiError::BadRequest(message) => assert!(message.contains("meerkat.runtime_id")),
            other => panic!("expected bad request, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_continue_session_route_rejects_reserved_mob_peer_meta_labels() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_service = state.session_service.clone();
        let created = session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(&state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,

                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("deferred session create should succeed");
        let session_id = created.session_id.to_string();
        let app = router(state);

        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(format!("/sessions/{session_id}/messages"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "session_id": session_id,
                            "prompt": "Continue",
                            "peer_meta": {
                                "labels": {
                                    "mob_id": "team"
                                }
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            payload["error"]
                .as_str()
                .is_some_and(|msg| msg.contains("reserved for Meerkat-owned runtime facts")),
            "reserved mob label rejection should explain the trust boundary: {}",
            String::from_utf8_lossy(&body)
        );
    }

    #[tokio::test]
    async fn test_append_system_context_route_returns_applied_status() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_service = state.session_service.clone();
        let pre_session = Session::new();
        let bindings = state
            .runtime_adapter
            .prepare_bindings(pre_session.id().clone())
            .await
            .expect("runtime bindings should prepare");
        let create_result = session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(&state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,

                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    resume_session: Some(pre_session),
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("deferred session create should succeed");
        let app = router(state);
        let session_id = create_result.session_id.to_string();

        let inject_request = axum::http::Request::builder()
            .method("POST")
            .uri(format!("/sessions/{session_id}/system_context"))
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({
                    "content": { "type": "text", "text": "Coordinate with the orchestrator." },
                    "source": "mob",
                    "idempotency_key": "ctx-rest-test"
                })
                .to_string(),
            ))
            .unwrap();
        let inject_response = app.clone().oneshot(inject_request).await.unwrap();
        let inject_status = inject_response.status();
        let inject_body = inject_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(
            inject_status,
            StatusCode::OK,
            "append system context failed: {}",
            String::from_utf8_lossy(&inject_body)
        );
        let inject_payload: serde_json::Value = serde_json::from_slice(&inject_body).unwrap();
        assert_eq!(inject_payload["status"], "applied");
    }

    #[tokio::test]
    async fn test_session_status_route_is_available_for_live_sessions() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_service = state.session_service.clone();
        let pre_session = Session::new();
        let bindings = state
            .runtime_adapter
            .prepare_bindings(pre_session.id().clone())
            .await
            .expect("runtime bindings should prepare");
        let create_result = session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(&state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,

                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    resume_session: Some(pre_session),
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("deferred session create should succeed");
        let app = router(state);
        let session_id = create_result.session_id.to_string();

        let request = axum::http::Request::builder()
            .method("GET")
            .uri(format!("/sessions/{session_id}/status"))
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();

        assert_eq!(
            status,
            StatusCode::OK,
            "runtime state request failed: {}",
            String::from_utf8_lossy(&body)
        );
    }

    #[tokio::test]
    async fn test_runtime_host_routes_report_read_only_projection() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let app = router(state);

        let request = axum::http::Request::builder()
            .method("GET")
            .uri("/runtime/host_info")
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            status,
            StatusCode::OK,
            "runtime host info failed: {}",
            String::from_utf8_lossy(&body)
        );
        let payload: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["process_name"], "meerkat-rest");
        assert!(
            payload["host_id"].as_str().unwrap().starts_with("process:")
                || payload["host_id"]
                    .as_str()
                    .unwrap()
                    .starts_with("realm-instance:")
        );
        assert!(
            matches!(
                payload["host_id_scope"].as_str(),
                Some("process" | "realm_instance")
            ),
            "unexpected host id scope: {payload}"
        );
        assert_eq!(
            payload["capabilities"]["features"]["runtime_backed_sessions"],
            true
        );
        assert_eq!(payload["capabilities"]["features"]["event_replay"], false);
        assert_eq!(payload["capabilities"]["features"]["artifacts"], false);
        assert_eq!(payload["capabilities"]["features"]["approvals"], false);
        assert_eq!(
            payload["capabilities"]["features"]["multi_host_mobs"],
            cfg!(feature = "mob"),
            "REST host projection must advertise the compiled multi-host mob surface"
        );

        let text = serde_json::to_string(&payload).unwrap();
        for forbidden in ["topology", "registry", "lease", "claim", "project"] {
            assert!(
                !text.contains(forbidden),
                "runtime host projection must not claim topology authority token `{forbidden}`: {text}"
            );
        }

        let request = axum::http::Request::builder()
            .method("GET")
            .uri("/runtime/health")
            .body(Body::empty())
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let health: Value = serde_json::from_slice(&body).unwrap();
        // Measured. REST reads the three session dimensions off the runtime
        // machine it already holds, so their presence here is the wiring pin:
        // a route that forgot to probe would publish `unmeasured:*` instead
        // and fail the next block.
        for measured in [
            "session_durability",
            "session_runtime_loop",
            "session_run_start",
            "session_liveness",
            "session_run_settlement",
        ] {
            assert_eq!(
                health["checks"][measured], "ok",
                "GET /runtime/health must publish `{measured}` as measured: {health}"
            );
            assert!(
                health["checks"]
                    .get(format!("unmeasured:{measured}"))
                    .is_none(),
                "a measured dimension must not also be published as unmeasured: {health}"
            );
        }
        // Unmeasured, and named rather than omitted. REST holds no
        // `DetachedJobService`, so `jobs` is the one dimension this surface
        // still cannot probe.
        assert_eq!(
            health["checks"]["unmeasured:jobs"], "degraded",
            "GET /runtime/health must name `unmeasured:jobs` as unmeasured coverage: {health}"
        );
        assert!(
            health["checks"]
                .get("unmeasured:session_liveness")
                .is_none(),
            "session_liveness is measured here now; a leftover unmeasured key \
             would double-publish the dimension: {health}"
        );
        // The third coverage vocabulary means a probe ran and could not read.
        // The probes answered on this host, so none may claim it failed.
        assert!(
            !health["checks"]
                .as_object()
                .expect("health payload carries a checks map")
                .keys()
                .any(|key| key.starts_with("unreadable:")),
            "no probe failed on this host, so none may claim it did: {health}"
        );
        // Unmeasured coverage is published, not folded into the rollup. A
        // `status` that is permanently `degraded` on every healthy host is
        // muted within a week, and then the real incident arrives to a silenced
        // alert.
        assert_eq!(
            health["status"], "ok",
            "a REST host with no measured fault must not stand permanently amber: {health}"
        );
        // The pin that would have caught this endpoint inheriting a rollup it
        // never computed. `build_runtime_host_info` embeds the probed-nothing
        // projection because it holds no runtime and can observe nothing; a
        // surface that CAN probe owes `host_info` the same health its own
        // health route publishes. Byte equality, not a spot check on `status`,
        // so a partially-wired `host_info` fails here too.
        assert_eq!(
            payload["health"], health,
            "GET /runtime/host_info must publish the health THIS surface \
             measured, not the projection default: {payload}"
        );
    }

    /// The single mapping that makes both REST runtime-host routes honest about
    /// their two session dimensions, pinned arm by arm.
    ///
    /// The `None` arm is the load-bearing one. Both route-level tests run
    /// against a host whose session registry answers, so `None` is reachable in
    /// production and unreachable in those fixtures: changing it to
    /// `Measured(Ok)` would republish `status: "ok"` on the strength of a
    /// dimension REST never read, with the rest of the suite green.
    ///
    /// The sibling pin for the JSON-RPC copy of this mapping is
    /// `meerkat_rpc::handlers::runtime_host::tests::a_session_population_probe_that_could_not_read_is_never_reported_as_measured`.
    #[test]
    fn rest_session_population_probe_that_could_not_read_is_never_reported_as_measured() {
        use meerkat::surface::RuntimeHealthObservation;
        use meerkat_contracts::RuntimeHostHealthStatus;

        assert_eq!(
            rest_observed_session_population(None),
            RuntimeHealthObservation::Unreadable,
            "an unreadable session registry is not a reading; publishing it as \
             `Measured(Ok)` mints a health claim nobody established, and as \
             `Measured(Degraded)` asserts a named population of bad sessions \
             nobody observed"
        );
        assert_eq!(
            rest_observed_session_population(Some(0)),
            RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Ok),
            "a probe that read the registry and found nobody affected has \
             earned its `ok`"
        );
        for count in [1usize, 2, 97] {
            assert_eq!(
                rest_observed_session_population(Some(count)),
                RuntimeHealthObservation::Measured(RuntimeHostHealthStatus::Degraded),
                "{count} affected session(s) is a measured fault, and it is \
                 `Degraded` rather than `Unhealthy` because both conditions \
                 this maps are per session and fenced: the host keeps serving \
                 everything else"
            );
        }
    }

    #[test]
    fn test_rest_path_feature_classifier_maps_feature_families() {
        // Every mob/mcp/schedule path in the catalog must classify to its
        // owning feature so host-info gating mirrors the cfg-gated router.
        for descriptor in meerkat_contracts::rest_path_catalog() {
            let path = descriptor.path;
            let expected = if path == "/mob" || path.starts_with("/mob/") {
                RestPathFeature::Mob
            } else if path.contains("/mcp/") {
                RestPathFeature::Mcp
            } else if path.starts_with("/schedule/")
                || path == "/schedules"
                || path.starts_with("/schedules/")
                || path == "/schedule"
            {
                RestPathFeature::Schedule
            } else {
                RestPathFeature::Always
            };
            assert_eq!(
                RestPathFeature::classify(path),
                expected,
                "path `{path}` classified to the wrong feature family",
            );
        }
        // Always-on families stay always-on.
        assert_eq!(
            RestPathFeature::classify("/sessions"),
            RestPathFeature::Always
        );
        assert_eq!(RestPathFeature::classify("/help"), RestPathFeature::Always);
    }

    #[test]
    fn test_host_info_rest_paths_omit_disabled_feature_routes() {
        // Construct options with mob/mcp/schedule force-disabled to model a
        // build compiled without those features, then apply the SAME filter
        // `rest_runtime_host_surface_options` uses.
        let mut options = meerkat::surface::RuntimeHostSurfaceOptions::process(
            "meerkat-rest",
            env!("CARGO_PKG_VERSION"),
        );
        options.mobs = false;
        options.mcp_live = false;
        options.schedules = false;

        let advertised: Vec<String> = meerkat_contracts::rest_path_catalog()
            .into_iter()
            .filter(|path| RestPathFeature::classify(path.path).is_enabled(&options))
            .map(|path| path.path.to_string())
            .collect();

        assert!(
            !advertised.is_empty(),
            "always-on routes must still be advertised"
        );
        for path in &advertised {
            assert!(
                !(path == "/mob" || path.starts_with("/mob/")),
                "no-mob build must not advertise mob route `{path}`",
            );
            assert!(
                !path.contains("/mcp/"),
                "no-mcp build must not advertise mcp route `{path}`",
            );
            assert!(
                !(path.starts_with("/schedule/")
                    || path == "/schedule"
                    || path == "/schedules"
                    || path.starts_with("/schedules/")),
                "no-schedule build must not advertise schedule route `{path}`",
            );
        }
        // Always-on routes survive the filter.
        assert!(advertised.iter().any(|p| p == "/sessions"));
        assert!(advertised.iter().any(|p| p == "/health"));

        // Conversely, enabling all three re-admits at least one path per family.
        options.mobs = true;
        options.mcp_live = true;
        options.schedules = true;
        let full: Vec<String> = meerkat_contracts::rest_path_catalog()
            .into_iter()
            .filter(|path| RestPathFeature::classify(path.path).is_enabled(&options))
            .map(|path| path.path.to_string())
            .collect();
        assert!(full.iter().any(|p| p.starts_with("/mob/")));
        assert!(full.iter().any(|p| p.contains("/mcp/")));
        assert!(full.iter().any(|p| p.starts_with("/schedules")));
    }

    #[tokio::test]
    async fn test_get_session_history_route_returns_messages_for_live_and_archived_sessions() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_service = state.session_service.clone();
        let created_session_id = create_completed_rest_runtime_session(&state).await;
        let session_id = created_session_id.to_string();

        let app = router(state.clone());
        let continue_request = axum::http::Request::builder()
            .method("POST")
            .uri(format!("/sessions/{session_id}/messages"))
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::to_vec(&serde_json::json!({
                    "session_id": session_id,
                    "prompt": "Follow up"
                }))
                .unwrap(),
            ))
            .unwrap();
        let continue_response = app.clone().oneshot(continue_request).await.unwrap();
        let continue_status = continue_response.status();
        let continue_body = continue_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(
            continue_status,
            StatusCode::OK,
            "second turn should succeed through the REST/session-runtime composition path: {}",
            String::from_utf8_lossy(&continue_body)
        );

        let request = axum::http::Request::builder()
            .method("GET")
            .uri(format!("/sessions/{session_id}/history?offset=1&limit=2"))
            .body(Body::empty())
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(status, StatusCode::OK);
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["session_id"], session_id);
        assert!(
            payload["message_count"].as_u64().unwrap_or(0) >= 4,
            "history should expose the full multi-turn transcript: {payload}"
        );
        assert_eq!(payload["offset"], 1);
        assert_eq!(payload["limit"], 2);
        assert_eq!(payload["has_more"], true);
        assert_eq!(payload["messages"].as_array().unwrap().len(), 2);

        session_service
            .archive_with_machine_protocol(
                &created_session_id,
                MachineSessionArchiveProtocol::from_machine(state.runtime_adapter.as_ref()),
            )
            .await
            .expect("archive should retire through machine authority");

        let archived_request = axum::http::Request::builder()
            .method("GET")
            .uri(format!("/sessions/{session_id}/history"))
            .body(Body::empty())
            .unwrap();
        let archived_response = app.clone().oneshot(archived_request).await.unwrap();
        let archived_status = archived_response.status();
        let archived_body = archived_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        assert_eq!(archived_status, StatusCode::OK);
        let archived_payload: serde_json::Value = serde_json::from_slice(&archived_body).unwrap();
        assert!(
            archived_payload["message_count"].as_u64().unwrap_or(0) >= 4,
            "archived history should preserve the transcript: {archived_payload}"
        );
        assert!(
            archived_payload["messages"].as_array().unwrap().len() >= 4,
            "archived history should return the full transcript"
        );

        ensure_rest_session_runtime_executor(&state, &created_session_id)
            .await
            .expect("REST runtime executor should attach");
        assert!(
            state
                .runtime_adapter
                .contains_session(&created_session_id)
                .await,
            "test should start with a stale runtime registration"
        );

        let continue_request = axum::http::Request::builder()
            .method("POST")
            .uri(format!("/sessions/{session_id}/messages"))
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::to_vec(&serde_json::json!({
                    "session_id": session_id,
                    "prompt": "should not resume archived session"
                }))
                .unwrap(),
            ))
            .unwrap();
        let continue_response = app.oneshot(continue_request).await.unwrap();
        assert_eq!(continue_response.status(), StatusCode::NOT_FOUND);
        assert!(
            !state
                .runtime_adapter
                .contains_session(&created_session_id)
                .await,
            "archived REST continue must not register runtime state"
        );
    }

    /// `POST /help` runs with exactly the two read-only reference tools and
    /// no live MCP adapter, and persists the launch policy that admits only
    /// them and the help marker; an ordinary `POST /sessions` is unchanged
    /// and keeps its adapter.
    #[cfg(feature = "mcp")]
    #[tokio::test]
    async fn test_help_route_runs_with_only_the_help_tools_and_no_live_mcp() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        async fn post(app: &axum::Router, uri: &str, body: serde_json::Value) -> serde_json::Value {
            let response = tokio::time::timeout(
                std::time::Duration::from_secs(30),
                app.clone().oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(uri)
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                ),
            )
            .await
            .expect("route timed out")
            .unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(
                status,
                StatusCode::OK,
                "{uri} failed: {}",
                String::from_utf8_lossy(&bytes)
            );
            serde_json::from_slice(&bytes).unwrap()
        }

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        state.llm_client_override = Some(Arc::new(ScriptedStructuredOutputClient {
            replies: vec!["ok", "ok"],
            requests: Arc::clone(&requests),
        }));
        let app = router(state.clone());

        let help = post(
            &app,
            "/help",
            serde_json::json!({ "question": "How do I add an MCP server?" }),
        )
        .await;
        let help_session = SessionId::parse(help["session_id"].as_str().unwrap()).unwrap();
        let mut tools: Vec<String> = requests.lock().unwrap()[0]
            .tools
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        tools.sort();
        assert_eq!(tools, ["skill_list_resources", "skill_read_resource"]);
        assert!(!state.mcp_sessions.read().await.contains_key(&help_session));
        let help_policy = meerkat_core::ops::ToolAccessPolicy::AllowList(
            ["skill_list_resources", "skill_read_resource"]
                .into_iter()
                .collect(),
        );
        let saved = state
            .session_service
            .load_authoritative_session(&help_session)
            .await
            .unwrap()
            .unwrap();
        let tooling = saved.session_metadata().unwrap().tooling;
        assert_eq!(
            tooling.spawn_tool_access_policy,
            Some(meerkat_core::ops::SpawnToolAccessPolicy::Restricted {
                policy: help_policy.clone()
            }),
            "POST /help persists the launch policy that admits only the help tools"
        );
        assert_eq!(tooling.tool_access_policy, Some(help_policy));
        assert_eq!(
            saved.metadata().get("meerkat.help_session"),
            Some(&serde_json::json!(true)),
            "POST /help marks its session as a help session"
        );

        let created = post(&app, "/sessions", serde_json::json!({ "prompt": "hello" })).await;
        let session = SessionId::parse(created["session_id"].as_str().unwrap()).unwrap();
        assert!(state.mcp_sessions.read().await.contains_key(&session));
    }

    /// A help session continues only on the live session `POST /help` built:
    /// while that runs, `POST /sessions/{id}/messages` takes the turn there
    /// with the help tools. Once the live session and its runtime are gone, a
    /// continue that would rebuild it from storage is refused with a typed
    /// error before any model call, and no MCP adapter is attached. An
    /// ordinary session continued the same way runs.
    #[cfg(feature = "mcp")]
    #[tokio::test]
    async fn test_a_help_session_continues_live_and_is_refused_cold() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        async fn post(
            app: &axum::Router,
            uri: &str,
            body: serde_json::Value,
        ) -> (StatusCode, serde_json::Value) {
            let response = tokio::time::timeout(
                std::time::Duration::from_secs(30),
                app.clone().oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(uri)
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                ),
            )
            .await
            .expect("route timed out")
            .unwrap();
            let status = response.status();
            let bytes = response.into_body().collect().await.unwrap().to_bytes();
            (status, serde_json::from_slice(&bytes).unwrap())
        }

        async fn end_live_session(state: &AppState, session_id: &SessionId) {
            state
                .session_service
                .discard_live_session(session_id)
                .await
                .expect("discard the live session");
            unregister_rest_runtime_until_terminal(&state.runtime_adapter, session_id).await;
        }

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        state.llm_client_override = Some(Arc::new(ScriptedStructuredOutputClient {
            replies: vec!["ok", "ok", "ok", "ok", "ok"],
            requests: Arc::clone(&requests),
        }));
        let app = router(state.clone());

        let (status, help) = post(
            &app,
            "/help",
            serde_json::json!({ "question": "How do I add an MCP server?" }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{help}");
        let help_session = SessionId::parse(help["session_id"].as_str().unwrap()).unwrap();
        let help_messages = format!("/sessions/{help_session}/messages");
        let (status, body) = post(
            &app,
            &help_messages,
            serde_json::json!({
                "session_id": help_session.to_string(),
                "prompt": "And how do I remove it?",
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let mut tools: Vec<String> = requests
            .lock()
            .unwrap()
            .last()
            .expect("the live help session asked the model")
            .tools
            .iter()
            .map(|tool| tool.name.to_string())
            .collect();
        tools.sort();
        assert_eq!(
            tools,
            ["skill_list_resources", "skill_read_resource"],
            "a live help session keeps its help tools"
        );
        let (status, created) =
            post(&app, "/sessions", serde_json::json!({ "prompt": "hello" })).await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let ordinary = SessionId::parse(created["session_id"].as_str().unwrap()).unwrap();

        end_live_session(&state, &help_session).await;
        let model_calls = requests.lock().unwrap().len();
        let (status, body) = post(
            &app,
            &help_messages,
            serde_json::json!({
                "session_id": help_session.to_string(),
                "prompt": "Read the MCP reference.",
            }),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert_eq!(body["code"], "SESSION_NOT_RUNNING", "{body}");
        assert_eq!(
            body["details"]["kind"], "help_session_not_resumable",
            "{body}"
        );
        assert_eq!(requests.lock().unwrap().len(), model_calls, "no model call");
        assert!(
            !state.mcp_sessions.read().await.contains_key(&help_session),
            "no MCP adapter was attached to the help session"
        );

        // Control: an ordinary session continued the same way runs.
        end_live_session(&state, &ordinary).await;
        let (status, body) = post(
            &app,
            &format!("/sessions/{ordinary}/messages"),
            serde_json::json!({
                "session_id": ordinary.to_string(),
                "prompt": "hello again",
            }),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(requests.lock().unwrap().len(), model_calls + 1);
    }

    #[tokio::test]
    async fn test_create_session_route_completes_in_runtime_backed_mode() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let app = router(state);

        let response = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            app.oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/sessions")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "prompt": "Remember RuntimeRouteFox and reply briefly."
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            ),
        )
        .await
        .expect("runtime-backed create route timed out")
        .unwrap();

        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            status,
            StatusCode::OK,
            "runtime-backed create failed: {}",
            String::from_utf8_lossy(&body)
        );
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(payload["session_id"].is_string());
        assert_eq!(payload["text"], "ok");
    }

    /// A `POST /sessions` whose reasoning effort level the route does not
    /// accept is refused by the session's build, before a session exists:
    /// HTTP 400 with the typed details, which name no created session, and
    /// no session is listed or stored afterwards. The mock client reports
    /// no route, so every level is refused as unknown.
    #[tokio::test]
    async fn test_create_session_refused_for_its_level_leaves_no_session() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let app = router(state.clone());

        // The level in both forms a create names it in: the direct member
        // and the nested `provider_params` key.
        for (form, body) in [
            (
                "direct",
                serde_json::json!({"prompt": "Reply briefly.", "reasoning_effort": "high"}),
            ),
            (
                "nested",
                serde_json::json!({
                    "prompt": "Reply briefly.",
                    "provider_params": {"reasoning_effort": "high"}
                }),
            ),
        ] {
            let response = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                app.clone().oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/sessions")
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                ),
            )
            .await
            .expect("the refused create route timed out")
            .unwrap();
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(status, StatusCode::BAD_REQUEST, "{form}: {payload}");
            assert_eq!(payload["code"], "INVALID_PARAMS", "{form}: {payload}");
            assert_eq!(
                payload["details"]["kind"], "reasoning_effort_refused",
                "{form}: {payload}"
            );
            assert_eq!(
                payload["details"]["reasoning_effort_refusal"]["reason"],
                "supported_levels_unknown",
                "{form}: {payload}"
            );
            assert_eq!(
                (
                    payload["details"].get("session_id"),
                    payload["details"].get("session_created"),
                ),
                (None, None),
                "{form}: the build refused the level before a session was created: {payload}"
            );
        }

        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri("/sessions")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let listed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(
            listed["sessions"],
            serde_json::json!([]),
            "a create refused for its level leaves no session listed"
        );
        let stored = state
            .session_service
            .list(meerkat_core::service::SessionQuery::default())
            .await
            .expect("list the sessions the service holds");
        assert!(
            stored.is_empty(),
            "a create refused for its level leaves no session: {} left",
            stored.len()
        );
    }

    // -----------------------------------------------------------------------
    // Structured output over REST: validate-first and extraction fallback
    // -----------------------------------------------------------------------

    /// The loop's default extraction prompt, verbatim.
    const REST_DEFAULT_EXTRACTION_PROMPT: &str = "Provide the final output as valid JSON \
matching the required schema. Output ONLY the JSON, no additional text or markdown formatting.";

    /// Scripted client for structured-output runs: answers the n-th request
    /// with the n-th scripted reply and records every request it receives.
    struct ScriptedStructuredOutputClient {
        replies: Vec<&'static str>,
        requests: Arc<std::sync::Mutex<Vec<LlmRequest>>>,
    }

    #[async_trait]
    impl LlmClient for ScriptedStructuredOutputClient {
        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a LlmRequest,
        ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
            let reply = {
                let mut requests = self.requests.lock().expect("recorded requests lock");
                requests.push(request.clone());
                self.replies
                    .get(requests.len() - 1)
                    .copied()
                    .expect("the run sent more requests than scripted")
            };
            Box::pin(stream::iter(vec![
                Ok(LlmEvent::TextDelta {
                    delta: reply.to_string(),
                    meta: None,
                }),
                Ok(LlmEvent::UsageUpdate {
                    usage: meerkat_core::TurnUsage::host_declared(
                        provider_for_successful_rest_test_model(&request.model),
                        &request.model,
                        meerkat_core::Usage::default(),
                    ),
                }),
                Ok(LlmEvent::Done {
                    outcome: LlmDoneOutcome::success(meerkat_core::StopReason::EndTurn),
                }),
            ]))
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// POST `/sessions` with an output schema through the real REST router,
    /// answered by the scripted replies. Returns the HTTP JSON body and the
    /// requests the run sent.
    async fn post_structured_output_session(
        replies: Vec<&'static str>,
    ) -> (serde_json::Value, Vec<LlmRequest>) {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        state.llm_client_override = Some(Arc::new(ScriptedStructuredOutputClient {
            replies,
            requests: Arc::clone(&requests),
        }));
        let app = router(state);

        let response = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            app.oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/sessions")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        json!({
                            "prompt": "Review the change and give a verdict.",
                            "output_schema": {
                                "type": "object",
                                "properties": {
                                    "verdict": {"type": "string", "enum": ["approve", "reject"]},
                                    "notes": {"type": "array", "items": {"type": "string"}}
                                },
                                "required": ["verdict", "notes"],
                                "additionalProperties": false
                            }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            ),
        )
        .await
        .expect("structured-output create route timed out")
        .unwrap();

        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            status,
            StatusCode::OK,
            "structured-output create failed: {}",
            String::from_utf8_lossy(&body)
        );
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let recorded = requests.lock().expect("recorded requests lock").clone();
        (payload, recorded)
    }

    fn rest_leads_with_schema_section(request: &LlmRequest) -> bool {
        matches!(
            request.messages.first(),
            Some(meerkat_core::Message::System(system))
                if system.content.matches(
                    meerkat_core::structured_output::OUTPUT_SCHEMA_INSTRUCTIONS_OPEN
                ).count() == 1
        )
    }

    fn json_keys(value: &serde_json::Value) -> std::collections::BTreeSet<String> {
        value
            .as_object()
            .expect("REST session response is a JSON object")
            .keys()
            .cloned()
            .collect()
    }

    /// Validate-first over REST: a final reply that already matches the schema
    /// becomes `structured_output` without an extraction request, and the
    /// REST session response has the same key set as the extraction-fallback
    /// response.
    #[tokio::test]
    async fn rest_create_session_validate_first_structured_output_reaches_response() {
        let (payload, requests) =
            post_structured_output_session(vec![r#"{"verdict":"approve","notes":["tidy"]}"#]).await;

        assert_eq!(
            requests.len(),
            1,
            "validate-first sends no extraction request"
        );
        assert!(
            rest_leads_with_schema_section(&requests[0]),
            "the request leads with exactly one schema section: {:?}",
            requests[0].messages.first()
        );
        assert!(payload["session_id"].is_string(), "{payload}");
        assert_eq!(
            payload["structured_output"],
            json!({"verdict": "approve", "notes": ["tidy"]})
        );
        assert_eq!(payload["text"], r#"{"verdict":"approve","notes":["tidy"]}"#);
        assert_eq!(payload["turns"], 1);
        assert_eq!(payload["tool_calls"], 0);
        assert!(payload.get("extraction_error").is_none(), "{payload}");
        assert!(
            payload["usage"].is_object(),
            "usage keeps its wire shape: {payload}"
        );

        let (fallback, _) = post_structured_output_session(vec![
            "Approved; one note: tidy.",
            r#"{"verdict":"approve","notes":["tidy"]}"#,
        ])
        .await;
        assert_eq!(
            json_keys(&payload),
            json_keys(&fallback),
            "both structured-output paths produce the same REST response keys"
        );
    }

    /// Extraction fallback over REST: a prose final reply fails validate-first,
    /// the unchanged extraction request runs (default prompt, temperature 0,
    /// no tools, same schema section), and the REST response carries the
    /// extracted value with `text` still the primary reply.
    #[tokio::test]
    async fn rest_create_session_extraction_fallback_structured_output_reaches_response() {
        let (payload, requests) = post_structured_output_session(vec![
            "Approved; one note: tidy.",
            r#"{"verdict":"approve","notes":["tidy"]}"#,
        ])
        .await;

        assert_eq!(requests.len(), 2, "the extraction request ran");
        assert!(rest_leads_with_schema_section(&requests[0]));
        assert!(rest_leads_with_schema_section(&requests[1]));
        assert_eq!(
            requests[0].messages.first(),
            requests[1].messages.first(),
            "the extraction request keeps the main turn's system prompt byte for byte"
        );
        let extraction = &requests[1];
        assert!(
            matches!(
                extraction.messages.last(),
                Some(meerkat_core::Message::User(user))
                    if user.text_content() == REST_DEFAULT_EXTRACTION_PROMPT
            ),
            "the unchanged extraction prompt closes the request: {:?}",
            extraction.messages.last()
        );
        assert_eq!(extraction.temperature, Some(0.0));
        assert!(extraction.tools.is_empty(), "no tools on extraction");

        assert_eq!(
            payload["structured_output"],
            json!({"verdict": "approve", "notes": ["tidy"]})
        );
        assert_eq!(payload["text"], "Approved; one note: tidy.");
        assert_eq!(payload["turns"], 2);
        assert!(payload.get("extraction_error").is_none(), "{payload}");
    }

    /// REST end-to-end acceptance for Ask 1: `injected_context` on session
    /// create materializes as typed injected-context transcript messages
    /// immediately before the first turn's user message, in order — visible
    /// through the history projection's typed `transcript_role`.
    #[tokio::test]
    async fn test_create_session_injected_context_lands_before_user_message() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let app = router(state);

        let response = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            app.clone().oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/sessions")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "prompt": "What changed?",
                            "injected_context": ["ambient alpha", "ambient beta"]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            ),
        )
        .await
        .expect("create with injected context timed out")
        .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let session_id = payload["session_id"]
            .as_str()
            .expect("session id")
            .to_string();

        let history_response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .method("GET")
                    .uri(format!("/sessions/{session_id}/history"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(history_response.status(), StatusCode::OK);
        let history_body = history_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let history: serde_json::Value = serde_json::from_slice(&history_body).unwrap();
        let user_channel: Vec<(String, String)> = history["messages"]
            .as_array()
            .expect("history messages")
            .iter()
            .filter(|message| message["role"] == "user")
            .map(|message| {
                (
                    message
                        .get("transcript_role")
                        .and_then(|role| role.as_str())
                        .unwrap_or("conversational")
                        .to_string(),
                    message["content"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect();
        assert_eq!(
            user_channel,
            vec![
                ("injected_context".to_string(), "ambient alpha".to_string()),
                ("injected_context".to_string(), "ambient beta".to_string()),
                ("conversational".to_string(), "What changed?".to_string()),
            ],
            "injected context must land as typed injected-context messages \
             immediately before the first turn's user message: {history}"
        );
    }

    #[test]
    fn test_comms_send_request_peer_request_invalid_stream_rejected_at_serde() {
        let err = serde_json::from_value::<CommsSendRequest>(json!({
            "session_id": "sid_123",
            "kind": "peer_request",
            "to": uuid::Uuid::new_v4().to_string(),
            "intent": "supervisor.bridge",
            "params": rest_supervisor_bridge_params(),
            "stream": "invalid"
        }))
        .expect_err("invalid stream must fail deserialization");
        assert!(
            err.to_string().contains("stream") || err.to_string().contains("invalid"),
            "expected serde error mentioning stream, got: {err}"
        );
    }

    #[test]
    fn test_comms_send_request_peer_response_invalid_status_rejected_at_serde() {
        let json = format!(
            r#"{{"session_id":"sid_123","kind":"peer_response","to":"{}","in_reply_to":"{}","status":"almost-done"}}"#,
            uuid::Uuid::new_v4(),
            uuid::Uuid::new_v4()
        );
        let err = serde_json::from_str::<CommsSendRequest>(&json)
            .expect_err("invalid status must fail deserialization");
        assert!(
            err.to_string().contains("status") || err.to_string().contains("almost-done"),
            "expected serde error mentioning status, got: {err}"
        );
    }

    #[test]
    fn test_comms_send_request_invalid_source_rejected_at_serde() {
        let json = r#"{"session_id":"sid_123","kind":"input","body":"hi","source":"webhookd"}"#;
        let err = serde_json::from_str::<CommsSendRequest>(json)
            .expect_err("invalid source must fail deserialization");
        assert!(
            err.to_string().contains("source") || err.to_string().contains("webhookd"),
            "expected serde error mentioning source, got: {err}"
        );
    }

    #[cfg(feature = "comms")]
    #[test]
    fn test_rest_comms_send_request_unknown_intent_fails_closed() {
        let err = serde_json::from_value::<CommsSendRequest>(json!({
            "session_id": "sid_123",
            "kind": "peer_request",
            "to": uuid::Uuid::new_v4().to_string(),
            "intent": "local.default",
            "params": rest_supervisor_bridge_params()
        }))
        .expect_err("unknown intent must fail before REST can dispatch");

        let message = err.to_string();
        assert!(
            message.contains("local.default") || message.contains("variant"),
            "expected unknown intent error, got: {message}"
        );
    }

    #[cfg(feature = "comms")]
    #[test]
    fn test_rest_comms_send_request_malformed_params_fails_closed() {
        let mut params = rest_supervisor_bridge_params();
        params["extra_behavior"] = json!(true);

        let err = serde_json::from_value::<CommsSendRequest>(json!({
            "session_id": "sid_123",
            "kind": "peer_request",
            "to": uuid::Uuid::new_v4().to_string(),
            "intent": "supervisor.bridge",
            "params": params
        }))
        .expect_err("malformed bridge params must fail before REST can dispatch");

        let message = err.to_string();
        assert!(
            message.contains("extra_behavior")
                || message.contains("unknown field")
                || message.contains("did not match any variant"),
            "expected unknown params field error, got: {message}"
        );
    }

    #[cfg(feature = "comms")]
    #[test]
    fn test_rest_comms_send_request_malformed_result_fails_closed() {
        let err = serde_json::from_value::<CommsSendRequest>(json!({
            "session_id": "sid_123",
            "kind": "peer_response",
            "to": uuid::Uuid::new_v4().to_string(),
            "in_reply_to": uuid::Uuid::new_v4().to_string(),
            "status": "completed",
            "result": {
                "result": "ack",
                "ok": true,
                "extra_behavior": true
            }
        }))
        .expect_err("malformed bridge result must fail before REST can dispatch");

        let message = err.to_string();
        assert!(
            message.contains("extra_behavior")
                || message.contains("unknown field")
                || message.contains("did not match any variant"),
            "expected unknown result field error, got: {message}"
        );
    }

    fn rest_supervisor_bridge_params() -> Value {
        let pubkey = [7u8; 32];
        json!({
            "command": "observe_member",
            "supervisor": {
                "name": "supervisor",
                "peer_id": meerkat_core::comms::PeerId::from_ed25519_pubkey(&pubkey).to_string(),
                "address": "inproc://supervisor",
                "pubkey": pubkey,
            },
            "epoch": 1,
            "protocol_version": 2,
        })
    }

    #[cfg(not(feature = "comms"))]
    #[test]
    fn test_resolve_keep_alive_rejects_when_comms_disabled() {
        let err = resolve_keep_alive(Some(true)).expect_err("keep_alive should be rejected");
        assert!(matches!(err, ApiError::BadRequest(_)));
    }

    #[cfg(not(feature = "comms"))]
    #[tokio::test]
    async fn test_continue_session_rejects_inherited_persisted_keep_alive_without_comms() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        for force_rebuild in [false, true] {
            let pre_session = Session::new();
            let session_id = pre_session.id().clone();
            let comms_name = format!("persisted-rest-agent-{session_id}");
            let bindings = state
                .runtime_adapter
                .prepare_bindings(session_id.clone())
                .await
                .expect("runtime bindings should prepare");
            let created = state
                .session_service
                .create_session(SvcCreateSessionRequest {
                    injected_context: Vec::new(),
                    model: resolved_default_model(&state).await,
                    prompt: "Hello".to_string().into(),
                    system_prompt: meerkat::SystemPromptOverride::Inherit,
                    max_tokens: Some(state.max_tokens),
                    event_tx: None,
                    initial_turn: InitialTurnPolicy::Defer,
                    deferred_prompt_policy: DeferredPromptPolicy::Discard,
                    build: Some(SessionBuildOptions {
                        resume_session: Some(pre_session),
                        comms_name: Some(comms_name),
                        keep_alive: true,
                        llm_client_override: state
                            .llm_client_override
                            .clone()
                            .map(encode_llm_client_override_for_service),
                        runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                        ..Default::default()
                    }),
                    labels: None,
                })
                .await
                .expect("persisted keep-alive fixture should be created");

            let outcome = Box::pin(continue_session_inner(
                &state,
                &created.session_id.to_string(),
                ContinueSessionRequest {
                    injected_context: None,
                    transient_turn_context: None,
                    session_id: created.session_id.to_string(),
                    prompt: ContentInput::Text("Continue".to_string()),
                    system_prompt: None,
                    output_schema: None,
                    structured_output_retries: None,
                    reasoning_effort: None,
                    keep_alive: None,
                    comms_name: None,
                    peer_meta: None,
                    verbose: false,
                    model: None,
                    provider: None,
                    auth_binding: None,
                    max_tokens: force_rebuild.then_some(state.max_tokens),
                    hooks_override: None,
                    enable_web_search: None,
                    skill_refs: None,
                    turn_tool_overlay: None,
                    additional_instructions: None,
                },
                None,
            ))
            .await;

            match outcome {
                RequestTerminal::RespondWithoutPublish(Err(ApiError::BadRequest(message))) => {
                    assert!(
                        message.contains("keep_alive requires comms support"),
                        "unexpected rejection for force_rebuild={force_rebuild}: {message}"
                    );
                }
                other => panic!(
                    "expected inherited keep_alive rejection for force_rebuild={force_rebuild}, got {other:?}"
                ),
            }
        }
    }

    #[cfg(feature = "comms")]
    #[test]
    fn test_resolve_keep_alive_allows_when_comms_enabled() {
        assert_eq!(resolve_keep_alive(Some(true)).unwrap(), Some(true));
        assert_eq!(resolve_keep_alive(Some(false)).unwrap(), Some(false));
        assert_eq!(resolve_keep_alive(None).unwrap(), None);
    }

    #[test]
    fn test_create_session_request_accepts_hooks_override_fixture() {
        let hooks_override = hooks_override_fixture();
        let req_json = serde_json::json!({
            "prompt": "Hello",
            "hooks_override": hooks_override,
        });

        let req: CreateSessionRequest = serde_json::from_value(req_json).unwrap();
        assert!(req.hooks_override.is_some());
        let overrides = req
            .hooks_override
            .expect("hooks override should be present");
        assert_eq!(overrides.entries.len(), 2);
        assert_eq!(
            overrides.entries[0].point,
            meerkat_core::HookPoint::PreToolExecution
        );
    }

    #[test]
    fn test_continue_session_request_accepts_hooks_override_fixture() {
        let hooks_override = hooks_override_fixture();
        let req_json = serde_json::json!({
            "session_id": "01234567-89ab-cdef-0123-456789abcdef",
            "prompt": "Continue",
            "hooks_override": hooks_override,
        });

        let req: ContinueSessionRequest = serde_json::from_value(req_json).unwrap();
        assert!(req.hooks_override.is_some());
        let overrides = req
            .hooks_override
            .expect("hooks override should be present");
        assert_eq!(overrides.entries.len(), 2);
        assert_eq!(
            overrides.entries[1].mode,
            meerkat_core::HookExecutionMode::Background
        );
    }

    /// A continue request that names the provider-neutral reasoning effort
    /// level, to set it or to clear it, rebuilds the session, as a request
    /// that names another part of the LLM identity does.
    #[test]
    fn test_rest_continue_reasoning_effort_requires_rebuild() {
        let request = |reasoning_effort: Option<serde_json::Value>| {
            let mut body = serde_json::json!({
                "session_id": "01234567-89ab-cdef-0123-456789abcdef",
                "prompt": "Continue",
            });
            if let Some(value) = reasoning_effort {
                body["reasoning_effort"] = value;
            }
            serde_json::from_value::<ContinueSessionRequest>(body).expect("continue request")
        };
        assert!(!rest_continue_requires_rebuild(&request(None)));
        for value in [
            serde_json::json!("high"),
            serde_json::json!({"action": "set", "value": "low"}),
            serde_json::json!({"action": "clear"}),
        ] {
            assert!(
                rest_continue_requires_rebuild(&request(Some(value.clone()))),
                "{value} decides the session's level"
            );
        }
    }

    /// The level of a create request reaches the build inside its provider
    /// params (two different levels are refused), and a continue request
    /// that sets or clears the level claims it on the rebuild.
    #[test]
    fn rest_reasoning_effort_build_params_and_resume_claim() {
        use meerkat_core::model_profile::capabilities::EffortLevel;

        let create = |body: serde_json::Value| {
            let request: CreateSessionRequest =
                serde_json::from_value(body).expect("create request");
            create_session_build_provider_params(&request)
        };
        let Ok(folded) = create(serde_json::json!({
            "prompt": "hello",
            "reasoning_effort": "high",
            "provider_params": {"temperature": 0.2},
        })) else {
            panic!("a level beside other params is folded");
        };
        let folded = folded.expect("params");
        assert_eq!(folded.reasoning_effort, Some(EffortLevel::High));
        assert_eq!(folded.temperature, Some(0.2));
        let Ok(nested) = create(serde_json::json!({
            "prompt": "hello",
            "reasoning_effort": "low",
            "provider_params": {"reasoning_effort": "low"},
        })) else {
            panic!("the same level in both is accepted");
        };
        assert_eq!(
            nested.and_then(|params| params.reasoning_effort),
            Some(EffortLevel::Low)
        );
        let Ok(none) = create(serde_json::json!({"prompt": "hello"})) else {
            panic!("a request without a level builds");
        };
        assert_eq!(none, None);
        match create(serde_json::json!({
            "prompt": "hello",
            "reasoning_effort": "high",
            "provider_params": {"reasoning_effort": "low"},
        })) {
            Err(ApiError::BadRequest(message)) => assert_eq!(
                message,
                "reasoning_effort is 'high' but provider_params.reasoning_effort is 'low': set \
                 one of them, or the same level in both"
            ),
            _ => panic!("two different levels are a bad request"),
        }
        let request: CreateSessionRequest = serde_json::from_value(serde_json::json!({
            "prompt": "hello",
            "reasoning_effort": "high",
        }))
        .expect("create request");
        assert!(create_session_resume_override_mask(&request, None).reasoning_effort);

        let resume = |reasoning_effort: Option<serde_json::Value>| {
            let mut body = serde_json::json!({
                "session_id": "01234567-89ab-cdef-0123-456789abcdef",
                "prompt": "Continue",
            });
            if let Some(value) = reasoning_effort {
                body["reasoning_effort"] = value;
            }
            let request: ContinueSessionRequest =
                serde_json::from_value(body).expect("continue request");
            match continue_session_build_provider_params(&request) {
                Ok((params, claims)) => (params.and_then(|params| params.reasoning_effort), claims),
                Err(error) => {
                    panic!("a continue request's level is never contradictory: {error:?}")
                }
            }
        };
        assert_eq!(
            resume(Some(serde_json::json!("medium"))),
            (Some(EffortLevel::Medium), true)
        );
        assert_eq!(
            resume(Some(serde_json::json!({"action": "clear"}))),
            (None, true),
            "a clear claims the level and names none"
        );
        assert_eq!(
            resume(None),
            (None, false),
            "absent keeps the recorded level"
        );
    }

    #[test]
    fn test_rest_continue_requires_rebuild_matches_surface_contract() {
        let mut req = ContinueSessionRequest {
            injected_context: None,
            transient_turn_context: None,
            session_id: "01234567-89ab-cdef-0123-456789abcdef".to_string(),
            prompt: ContentInput::Text("Continue".to_string()),
            system_prompt: None,
            output_schema: None,
            structured_output_retries: None,
            reasoning_effort: None,
            keep_alive: None,
            comms_name: None,
            peer_meta: None,
            verbose: false,
            model: None,
            provider: None,
            auth_binding: None,
            max_tokens: None,
            hooks_override: None,
            enable_web_search: None,
            skill_refs: None,
            turn_tool_overlay: None,
            additional_instructions: None,
        };
        assert!(!rest_continue_requires_rebuild(&req));

        req.model = Some("gpt-5.4".into());
        assert!(rest_continue_requires_rebuild(&req));
        req.model = None;

        req.auth_binding = Some(meerkat_contracts::WireAuthBindingRef {
            realm: meerkat_core::RealmId::parse("dev").expect("valid realm"),
            binding: meerkat_core::BindingId::parse("default_openai").expect("valid binding"),
            profile: None,
        });
        assert!(rest_continue_requires_rebuild(&req));
        req.auth_binding = None;

        req.turn_tool_overlay = Some(meerkat_core::service::PublicTurnToolOverlay::default());
        assert!(
            !rest_continue_requires_rebuild(&req),
            "turn tool overlay stays on the live path"
        );
        req.turn_tool_overlay = None;

        req.additional_instructions = Some(vec!["extra".to_string()]);
        assert!(
            !rest_continue_requires_rebuild(&req),
            "additional instructions stay on the live path"
        );
        req.additional_instructions = None;

        req.system_prompt = Some("ordinary turn-boundary system".to_string());
        assert!(
            !rest_continue_requires_rebuild(&req),
            "system prompt stays on the live turn-boundary path"
        );
        assert_eq!(
            rest_continue_system_prompts(&req),
            vec!["ordinary turn-boundary system"],
            "REST continue lowers the requested System exactly once"
        );
        req.system_prompt = None;
        assert!(rest_continue_system_prompts(&req).is_empty());

        req.enable_web_search = Some(true);
        assert!(rest_continue_requires_rebuild(&req));
        req.enable_web_search = None;

        req.comms_name = Some("agent-a".to_string());
        assert!(rest_continue_requires_rebuild(&req));
    }

    #[tokio::test]
    async fn test_continue_session_invalid_keep_alive_is_side_effect_free() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_service = state.session_service.clone();
        let created = session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(&state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("deferred session create should succeed");
        let session_id = created.session_id.to_string();
        let app = router(state);

        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(format!("/sessions/{session_id}/messages"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "session_id": session_id,
                            "prompt": "Continue",
                            "keep_alive": true
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["error"], "keep_alive requires comms_name");

        let session = session_service
            .load_authoritative_session(&created.session_id)
            .await
            .expect("load should succeed")
            .expect("session should still exist");
        let metadata = session.session_metadata().expect("metadata should exist");
        assert!(
            !metadata.keep_alive,
            "failed request must not persist keep_alive"
        );
        assert!(metadata.comms_name.is_none());
    }

    #[cfg(feature = "comms")]
    #[tokio::test]
    async fn test_continue_session_keep_alive_live_missing_failure_unregisters_new_runtime() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let created = state
            .session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(&state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    comms_name: Some("stale-rest-agent".to_string()),
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("deferred comms session create should succeed");
        let session_id = created.session_id;
        state
            .session_service
            .discard_live_session(&session_id)
            .await
            .expect("discard live session");
        unregister_rest_runtime_until_terminal(&state.runtime_adapter, &session_id).await;
        assert!(
            !state.runtime_adapter.contains_session(&session_id).await,
            "test starts with no live runtime registration"
        );

        let outcome = Box::pin(continue_session_inner(
            &state,
            &session_id.to_string(),
            ContinueSessionRequest {
                injected_context: None,
                transient_turn_context: None,
                session_id: session_id.to_string(),
                prompt: ContentInput::Text("Continue".to_string()),
                system_prompt: None,
                output_schema: None,
                structured_output_retries: None,
                reasoning_effort: None,
                keep_alive: Some(true),
                comms_name: None,
                peer_meta: None,
                verbose: false,
                model: None,
                provider: None,
                auth_binding: None,
                max_tokens: None,
                hooks_override: None,
                enable_web_search: None,
                skill_refs: None,
                turn_tool_overlay: None,
                additional_instructions: None,
            },
            None,
        ))
        .await;

        match outcome {
            RequestTerminal::RespondWithoutPublish(Err(ApiError::BadRequest(message))) => {
                assert!(
                    message.contains("session created with comms_name"),
                    "expected live-missing keep_alive rejection: {message}"
                );
            }
            other => panic!("expected live-missing keep_alive rejection, got {other:?}"),
        }
        assert!(
            !state.runtime_adapter.contains_session(&session_id).await,
            "failed keep_alive continue must not leave the recovered runtime registered"
        );
    }

    #[tokio::test]
    async fn test_continue_session_validation_failure_unregisters_new_runtime() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let created = state
            .session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(&state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("deferred session create should succeed");
        let session_id = created.session_id;
        unregister_rest_runtime_until_terminal(&state.runtime_adapter, &session_id).await;
        assert!(
            !state.runtime_adapter.contains_session(&session_id).await,
            "test starts with no runtime registration"
        );

        let outcome = Box::pin(continue_session_inner(
            &state,
            &session_id.to_string(),
            ContinueSessionRequest {
                injected_context: None,
                transient_turn_context: None,
                session_id: session_id.to_string(),
                prompt: inline_video_prompt(),
                system_prompt: None,
                output_schema: None,
                structured_output_retries: None,
                reasoning_effort: None,
                keep_alive: None,
                comms_name: None,
                peer_meta: None,
                verbose: false,
                model: None,
                provider: None,
                auth_binding: None,
                max_tokens: None,
                hooks_override: None,
                enable_web_search: None,
                skill_refs: None,
                turn_tool_overlay: None,
                additional_instructions: None,
            },
            None,
        ))
        .await;

        match outcome {
            RequestTerminal::RespondWithoutPublish(Err(ApiError::BadRequestWithData {
                message,
                code,
                details,
            })) => {
                assert_eq!(code, "UNSUPPORTED_MODEL_CAPABILITY");
                assert!(
                    message.contains("inline video"),
                    "expected inline video validation failure: {message}"
                );
                assert_eq!(
                    details["unsupported_capability"]["capability"],
                    serde_json::json!("inline_video")
                );
            }
            other => panic!("expected bad request validation failure, got {other:?}"),
        }
        assert!(
            !state.runtime_adapter.contains_session(&session_id).await,
            "failed non-rebuild validation must not leave a new runtime registration"
        );
    }

    #[tokio::test]
    async fn test_continue_session_validation_failure_preserves_existing_runtime() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let created = state
            .session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(&state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("deferred session create should succeed");
        let session_id = created.session_id;
        ensure_rest_session_runtime_executor(&state, &session_id)
            .await
            .expect("REST runtime executor should attach");
        assert!(
            state.runtime_adapter.contains_session(&session_id).await,
            "test requires a pre-existing runtime registration"
        );

        let outcome = Box::pin(continue_session_inner(
            &state,
            &session_id.to_string(),
            ContinueSessionRequest {
                injected_context: None,
                transient_turn_context: None,
                session_id: session_id.to_string(),
                prompt: inline_video_prompt(),
                system_prompt: None,
                output_schema: None,
                structured_output_retries: None,
                reasoning_effort: None,
                keep_alive: None,
                comms_name: None,
                peer_meta: None,
                verbose: false,
                model: None,
                provider: None,
                auth_binding: None,
                max_tokens: None,
                hooks_override: None,
                enable_web_search: None,
                skill_refs: None,
                turn_tool_overlay: None,
                additional_instructions: None,
            },
            None,
        ))
        .await;

        match outcome {
            RequestTerminal::RespondWithoutPublish(Err(ApiError::BadRequestWithData {
                message,
                code,
                details,
            })) => {
                assert_eq!(code, "UNSUPPORTED_MODEL_CAPABILITY");
                assert!(
                    message.contains("inline video"),
                    "expected inline video validation failure: {message}"
                );
                assert_eq!(
                    details["unsupported_capability"]["capability"],
                    serde_json::json!("inline_video")
                );
            }
            other => panic!("expected bad request validation failure, got {other:?}"),
        }
        assert!(
            state.runtime_adapter.contains_session(&session_id).await,
            "failed non-rebuild validation must preserve an existing runtime registration"
        );
    }

    #[tokio::test]
    async fn test_continue_session_rebuild_validation_failure_preserves_existing_runtime() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let created = state
            .session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(&state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("deferred session create should succeed");
        let session_id = created.session_id;
        ensure_rest_session_runtime_executor(&state, &session_id)
            .await
            .expect("REST runtime executor should attach");
        assert!(
            state.runtime_adapter.contains_session(&session_id).await,
            "test requires a pre-existing runtime registration"
        );

        let outcome = Box::pin(continue_session_inner(
            &state,
            &session_id.to_string(),
            ContinueSessionRequest {
                injected_context: None,
                transient_turn_context: None,
                session_id: session_id.to_string(),
                prompt: ContentInput::Text("Continue".to_string()),
                system_prompt: None,
                output_schema: None,
                structured_output_retries: None,
                reasoning_effort: None,
                keep_alive: None,
                comms_name: None,
                peer_meta: None,
                verbose: false,
                model: Some("gpt-5.4".to_string()),
                provider: Some(Provider::Anthropic),
                auth_binding: None,
                max_tokens: None,
                hooks_override: None,
                enable_web_search: None,
                skill_refs: None,
                turn_tool_overlay: None,
                additional_instructions: None,
            },
            None,
        ))
        .await;

        match outcome {
            RequestTerminal::RespondWithoutPublish(Err(ApiError::BadRequest(message))) => {
                assert!(
                    message.contains("provider"),
                    "expected provider validation failure after prepare: {message}"
                );
            }
            other => panic!("expected bad request validation failure, got {other:?}"),
        }
        assert!(
            state.runtime_adapter.contains_session(&session_id).await,
            "failed rebuild validation must preserve an existing runtime registration"
        );
    }

    /// A continue that names a level the session's route refuses is the
    /// caller's request, refused: the rebuild's typed refusal is answered as
    /// the create answers it (400, `INVALID_PARAMS`, the typed details), not
    /// as an internal error. The session is one this server does not hold
    /// live (the rebuild of a session it holds live is answered busy before
    /// any build, whichever field asked for it): the refused rebuild leaves
    /// no live session and no runtime registration behind.
    #[tokio::test]
    async fn test_continue_session_rebuild_refused_level_answers_400_with_the_typed_details() {
        use meerkat_contracts::wire::runtime::WireTurnMetadataOverride;
        use meerkat_core::model_profile::capabilities::EffortLevel;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_id = create_completed_rest_runtime_session(&state).await;
        state
            .session_service
            .discard_live_session(&session_id)
            .await
            .expect("discard the live session");
        unregister_rest_runtime_session_until_terminal_for_test(&state, &session_id).await;

        let outcome = Box::pin(continue_session_inner(
            &state,
            &session_id.to_string(),
            ContinueSessionRequest {
                injected_context: None,
                transient_turn_context: None,
                session_id: session_id.to_string(),
                prompt: ContentInput::Text("Continue".to_string()),
                system_prompt: None,
                output_schema: None,
                structured_output_retries: None,
                reasoning_effort: Some(WireTurnMetadataOverride::Set(EffortLevel::High)),
                keep_alive: None,
                comms_name: None,
                peer_meta: None,
                verbose: false,
                model: None,
                provider: None,
                auth_binding: None,
                max_tokens: None,
                hooks_override: None,
                enable_web_search: None,
                skill_refs: None,
                turn_tool_overlay: None,
                additional_instructions: None,
            },
            None,
        ))
        .await;

        match outcome {
            RequestTerminal::RespondWithoutPublish(Err(error)) => {
                let (status, payload) = api_error_status_and_payload(error).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
                assert_eq!(payload["code"], "INVALID_PARAMS", "{payload}");
                assert_eq!(
                    payload["details"]["kind"], "reasoning_effort_refused",
                    "{payload}"
                );
                assert_eq!(payload["details"]["retryable"], false, "{payload}");
                assert_eq!(
                    payload["details"]["reasoning_effort_refusal"]["reason"],
                    "supported_levels_unknown",
                    "{payload}"
                );
                assert_eq!(
                    payload["details"]["reasoning_effort_refusal"]["requested"], "high",
                    "{payload}"
                );
            }
            other => panic!("expected the typed refusal, got {other:?}"),
        }
        assert_eq!(
            (
                state
                    .session_service
                    .has_live_session(&session_id)
                    .await
                    .expect("check the live session"),
                state.runtime_adapter.contains_session(&session_id).await,
            ),
            (false, false),
            "a refused rebuild leaves no live session and no runtime registration behind"
        );
    }

    /// A continue that names a level on a session this server still holds
    /// live (the ordinary case after a completed turn) is answered busy
    /// before any build, as every field that rebuilds the session is: HTTP
    /// 500, `INTERNAL_ERROR`, "session is busy". Nothing is changed: the
    /// session is live and registered as before. A documented limit (Known
    /// limitations), pinned here as it is.
    #[tokio::test]
    async fn test_continue_session_level_on_a_live_session_answers_500_session_is_busy() {
        use meerkat_contracts::wire::runtime::WireTurnMetadataOverride;
        use meerkat_core::model_profile::capabilities::EffortLevel;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_id = create_completed_rest_runtime_session(&state).await;
        assert_eq!(
            (
                state
                    .session_service
                    .has_live_session(&session_id)
                    .await
                    .expect("check the live session"),
                state.runtime_adapter.contains_session(&session_id).await,
            ),
            (true, true),
            "the server holds the session live after its completed turn"
        );

        let outcome = Box::pin(continue_session_inner(
            &state,
            &session_id.to_string(),
            ContinueSessionRequest {
                injected_context: None,
                transient_turn_context: None,
                session_id: session_id.to_string(),
                prompt: ContentInput::Text("Continue".to_string()),
                system_prompt: None,
                output_schema: None,
                structured_output_retries: None,
                reasoning_effort: Some(WireTurnMetadataOverride::Set(EffortLevel::High)),
                keep_alive: None,
                comms_name: None,
                peer_meta: None,
                verbose: false,
                model: None,
                provider: None,
                auth_binding: None,
                max_tokens: None,
                hooks_override: None,
                enable_web_search: None,
                skill_refs: None,
                turn_tool_overlay: None,
                additional_instructions: None,
            },
            None,
        ))
        .await;

        match outcome {
            RequestTerminal::RespondWithoutPublish(Err(error)) => {
                let (status, payload) = api_error_status_and_payload(error).await;
                assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{payload}");
                assert_eq!(payload["code"], "INTERNAL_ERROR", "{payload}");
                assert!(
                    payload["error"]
                        .as_str()
                        .is_some_and(|text| text.contains("session is busy")),
                    "{payload}"
                );
            }
            other => panic!("expected the busy answer, got {other:?}"),
        }
        assert_eq!(
            (
                state
                    .session_service
                    .has_live_session(&session_id)
                    .await
                    .expect("check the live session"),
                state.runtime_adapter.contains_session(&session_id).await,
            ),
            (true, true),
            "the refused continue changes nothing: the session is live and registered"
        );
    }

    /// A message that names the reasoning effort level, or a model, for a
    /// session this server holds live is not served, and it is refused the
    /// same way whether or not a turn is running: at once, with REST's own
    /// answer (HTTP 500, `INTERNAL_ERROR`, a text that says the session is
    /// busy), and nothing is stored or queued for it. A turn that is running
    /// and a plain message queued behind it both complete, and the session
    /// takes its next turn. The answer is never a JSON-RPC error text.
    ///
    /// `provider_params` is not a member of this request: a message that
    /// carries it is read without it, as a plain message, and sets no level.
    #[tokio::test]
    async fn test_continue_session_level_on_a_live_session_is_refused_at_once_busy_or_idle() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        // Bounds a failure only; the passing path never waits for it.
        const FAILURE_BOUND: std::time::Duration = std::time::Duration::from_mins(1);
        for (form, change) in [
            ("level", serde_json::json!({"reasoning_effort": "high"})),
            (
                "clear",
                serde_json::json!({"reasoning_effort": {"action": "clear"}}),
            ),
            ("model", serde_json::json!({"model": "claude-opus-4-8"})),
        ] {
            let temp = TempDir::new().unwrap();
            let mut state = load_rest_state_with_capacity(&temp, 4).await;
            let calls = Arc::new(tokio::sync::watch::channel(0).0);
            let release = Arc::new(tokio::sync::Semaphore::new(0));
            state.llm_client_override = Some(Arc::new(BlockingMockLlmClient {
                calls: Arc::clone(&calls),
                release: Arc::clone(&release),
            }));
            let session_id = create_deferred_rest_runtime_session(&state).await;
            let app = router(state.clone());
            let post = |body: serde_json::Value| {
                let app = app.clone();
                let uri = format!("/sessions/{session_id}/messages");
                tokio::spawn(async move {
                    let response = app
                        .oneshot(
                            axum::http::Request::builder()
                                .method("POST")
                                .uri(uri)
                                .header("content-type", "application/json")
                                .body(Body::from(body.to_string()))
                                .unwrap(),
                        )
                        .await
                        .unwrap();
                    let status = response.status();
                    let body = response.into_body().collect().await.unwrap().to_bytes();
                    let payload: serde_json::Value = serde_json::from_slice(&body)
                        .unwrap_or_else(|_| serde_json::json!(String::from_utf8_lossy(&body)));
                    (status, payload)
                })
            };
            let message = |prompt: &str| serde_json::json!({"session_id": session_id.to_string(), "prompt": prompt});
            let active_inputs = || async {
                state
                    .runtime_adapter
                    .list_active_inputs(&session_id)
                    .await
                    .expect("the session's active inputs")
                    .len()
            };
            let assert_not_served = |answer: &(StatusCode, serde_json::Value), when: &str| {
                let (status, payload) = answer;
                assert_eq!(
                    *status,
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "{form}, {when}: {payload}"
                );
                assert_eq!(
                    payload["code"], "INTERNAL_ERROR",
                    "{form}, {when}: {payload}"
                );
                let text = payload["error"].as_str().unwrap_or_default();
                assert!(
                    text.contains("session is busy"),
                    "{form}, {when}: {payload}"
                );
                assert!(
                    !text.contains("-32600") && !text.contains("destroyed"),
                    "{form}, {when}: the answer is REST's own: {payload}"
                );
            };
            let mut change_message = message("change the session");
            for (member, value) in change.as_object().expect("a change is an object") {
                change_message[member.as_str()] = value.clone();
            }

            // While a turn runs: refused at once, and nothing is stored.
            let running = post(message("hold the turn open"));
            wait_for_rest_llm_calls(&calls, 1, "the turn reaches the LLM").await;
            assert_eq!(active_inputs().await, 1, "{form}: the running turn's input");
            let refused = tokio::time::timeout(FAILURE_BOUND, post(change_message.clone()))
                .await
                .unwrap_or_else(|_| panic!("{form}: the change is answered while the turn runs"))
                .expect("change task");
            assert!(!running.is_finished(), "{form}: the turn is still running");
            assert_not_served(&refused, "while a turn runs");
            assert_eq!(
                active_inputs().await,
                1,
                "{form}: the refused message stored and queued nothing"
            );

            // A plain message behind the running turn queues, and both run.
            let mut plain = post(message("plain behind"));
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(300), &mut plain)
                    .await
                    .is_err(),
                "{form}: a plain message waits behind the running turn"
            );
            release.add_permits(16);
            let (status, payload) = tokio::time::timeout(FAILURE_BOUND, running)
                .await
                .expect("the running turn finishes once released")
                .expect("running turn task");
            assert_eq!(
                status,
                StatusCode::OK,
                "{form}: the running turn: {payload}"
            );
            let (status, payload) = tokio::time::timeout(FAILURE_BOUND, plain)
                .await
                .expect("the queued message finishes")
                .expect("queued message task");
            assert_eq!(
                status,
                StatusCode::OK,
                "{form}: the queued message: {payload}"
            );

            // On the idle live session: the same answer, and nothing stored.
            assert_eq!(active_inputs().await, 0, "{form}: the session is idle");
            let refused = tokio::time::timeout(FAILURE_BOUND, post(change_message))
                .await
                .unwrap_or_else(|_| panic!("{form}: the change is answered on the idle session"))
                .expect("change task");
            assert_not_served(&refused, "when idle");
            assert_eq!(active_inputs().await, 0, "{form}: nothing stored when idle");

            // The session takes its next turn.
            let (status, payload) = tokio::time::timeout(FAILURE_BOUND, post(message("next turn")))
                .await
                .expect("the next turn finishes")
                .expect("next turn task");
            assert_eq!(status, StatusCode::OK, "{form}: the next turn: {payload}");
        }

        // `provider_params` is not read on this request: the message runs
        // as a plain one.
        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 4).await;
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_id = create_deferred_rest_runtime_session(&state).await;
        let response = router(state)
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri(format!("/sessions/{session_id}/messages"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "session_id": session_id.to_string(),
                            "prompt": "a message with provider params",
                            "provider_params": {"reasoning_effort": "high"}
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            status,
            StatusCode::OK,
            "a message that carries `provider_params` runs as a plain message: {}",
            String::from_utf8_lossy(&body)
        );
    }

    #[tokio::test]
    async fn test_continue_session_rebuild_waits_for_runtime_registration_lock_before_prepare() {
        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let created = state
            .session_service
            .create_session(SvcCreateSessionRequest {
                injected_context: Vec::new(),
                model: resolved_default_model(&state).await,
                prompt: "Hello".to_string().into(),
                system_prompt: meerkat::SystemPromptOverride::Inherit,
                max_tokens: Some(state.max_tokens),
                event_tx: None,
                initial_turn: InitialTurnPolicy::Defer,
                deferred_prompt_policy: DeferredPromptPolicy::Discard,
                build: Some(SessionBuildOptions {
                    custom_models: std::collections::BTreeMap::new(),
                    image_generation_provider: None,
                    auto_compact_threshold_override: None,
                    compaction_curator_override: None,
                    llm_client_override: state
                        .llm_client_override
                        .clone()
                        .map(encode_llm_client_override_for_service),
                    ..Default::default()
                }),
                labels: None,
            })
            .await
            .expect("deferred session create should succeed");
        let session_id = created.session_id;
        unregister_rest_runtime_until_terminal(&state.runtime_adapter, &session_id).await;

        let registration_lock = rest_runtime_registration_lock(&state, &session_id);
        let registration_guard = registration_lock.mutex().lock().await;
        let continue_state = state.clone();
        let continue_session_id = session_id.clone();
        let mut continue_task = tokio::spawn(async move {
            Box::pin(continue_session_inner(
                &continue_state,
                &continue_session_id.to_string(),
                ContinueSessionRequest {
                    injected_context: None,
                    transient_turn_context: None,
                    session_id: continue_session_id.to_string(),
                    prompt: ContentInput::Text("Continue".to_string()),
                    system_prompt: None,
                    output_schema: None,
                    structured_output_retries: None,
                    reasoning_effort: None,
                    keep_alive: None,
                    comms_name: None,
                    peer_meta: None,
                    verbose: false,
                    model: Some("gpt-5.4".to_string()),
                    provider: Some(Provider::Anthropic),
                    auth_binding: None,
                    max_tokens: None,
                    hooks_override: None,
                    enable_web_search: None,
                    skill_refs: None,
                    turn_tool_overlay: None,
                    additional_instructions: None,
                },
                None,
            ))
            .await
        });

        tokio::select! {
            result = &mut continue_task => {
                panic!("rebuild continue completed before taking the runtime registration lock: {result:?}");
            }
            () = tokio::time::sleep(std::time::Duration::from_millis(50)) => {}
        }
        assert!(
            !state.runtime_adapter.contains_session(&session_id).await,
            "rebuild continue must not prepare runtime bindings while registration lock is held"
        );

        drop(registration_guard);
        drop(registration_lock);
        // Awaiting the task is the signal; the deadline only bounds a broken
        // run (a whole rebuild turn under a loaded threaded run can exceed 5 s).
        let outcome = tokio::time::timeout(std::time::Duration::from_secs(30), continue_task)
            .await
            .expect("rebuild continue should finish after lock release")
            .expect("rebuild continue task should not panic");
        match outcome {
            RequestTerminal::RespondWithoutPublish(Err(ApiError::BadRequest(message))) => {
                assert!(
                    message.contains("provider"),
                    "expected provider validation failure after lock release: {message}"
                );
            }
            other => panic!("expected bad request validation failure, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn rest_new_runtime_cleanup_preserves_pending_pre_admission() {
        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 1).await;
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_id = create_completed_rest_runtime_session(&state).await;
        unregister_rest_runtime_until_terminal(&state.runtime_adapter, &session_id).await;
        let runtime_was_registered = state.runtime_adapter.contains_session(&session_id).await;
        state
            .runtime_adapter
            .prepare_bindings(session_id.clone())
            .await
            .expect("prepare new runtime binding");
        let input_id = meerkat_core::lifecycle::InputId::new();
        let admission = state
            .session_service
            .reserve_runtime_turn_admission(&session_id)
            .await
            .expect("reserve pending runtime admission");
        insert_rest_runtime_pre_admission(
            &state.runtime_pre_admissions,
            session_id.clone(),
            input_id.clone(),
            admission,
        )
        .await
        .expect("insert pending pre-admission");

        unregister_rest_runtime_if_new(&state, &session_id, runtime_was_registered)
            .await
            .expect("active runtime input must make cleanup a no-op");
        assert!(
            state.runtime_adapter.contains_session(&session_id).await,
            "cleanup must preserve a new runtime registration with pending active admission"
        );

        discard_rest_runtime_pre_admission(&state.runtime_pre_admissions, &session_id, &input_id)
            .await;
    }

    #[tokio::test]
    async fn rest_runtime_cleanup_preserves_completion_outcome() {
        let temp = TempDir::new().unwrap();
        let state = load_rest_state_with_capacity(&temp, 1).await;
        let session_id = SessionId::new();
        let handle = runtime_terminated_completion_handle(
            &state.runtime_adapter,
            &session_id,
            "cleanup preserves outcome",
        )
        .await;
        let handle = wrap_rest_runtime_completion_cleanup(state, session_id, handle);

        let outcome = handle
            .wait()
            .await
            .expect("cleanup-preserved completion handle should resolve");

        assert!(
            matches!(
                outcome,
                meerkat_runtime::CompletionOutcome::RuntimeTerminated { .. }
            ),
            "cleanup failure must not synthesize a runtime terminal outcome: {outcome:?}"
        );
    }

    /// A completed turn's cleanup joins the runtime's teardown until terminal:
    /// an unregister saga that outlasts the plain unregister's caller grace
    /// must not fail the cleanup and withhold the outcome. The grace is set to
    /// zero on this machine and the saga is held, so the plain unregister
    /// would report `UnregisterInProgress` at once; the outcome is delivered
    /// only after the released saga reaches terminal, with the runtime gone.
    #[tokio::test]
    async fn rest_completion_cleanup_joins_runtime_teardown_past_the_caller_grace() {
        let temp = TempDir::new().unwrap();
        let state = load_rest_state_with_capacity(&temp, 1).await;
        let session_id = SessionId::new();
        let handle = runtime_terminated_completion_handle(
            &state.runtime_adapter,
            &session_id,
            "cleanup joins the held teardown",
        )
        .await;
        state
            .runtime_adapter
            .test_set_unregister_caller_wait_grace(std::time::Duration::ZERO);
        let (saga_entered, release_saga) = state.runtime_adapter.test_hold_next_unregister_saga();
        let adapter = Arc::clone(&state.runtime_adapter);
        let outcome_session_id = session_id.clone();
        let waiting = tokio::spawn(async move {
            let outcome =
                wrap_rest_runtime_completion_cleanup(state, outcome_session_id.clone(), handle)
                    .wait()
                    .await;
            let runtime_gone = !adapter.contains_session(&outcome_session_id).await;
            (outcome, runtime_gone)
        });
        tokio::time::timeout(std::time::Duration::from_secs(30), saga_entered)
            .await
            .expect("the completion cleanup starts the unregister saga")
            .expect("the saga hold stays armed");
        release_saga.send(()).expect("the saga waits on its hold");

        let (outcome, runtime_gone) =
            tokio::time::timeout(std::time::Duration::from_secs(30), waiting)
                .await
                .expect("the completion resolves once the teardown reached terminal")
                .expect("the completion waiter joins");
        let outcome = outcome.expect("the completed turn's outcome is delivered, not withheld");
        assert!(
            matches!(
                outcome,
                meerkat_runtime::CompletionOutcome::RuntimeTerminated { .. }
            ),
            "the completion keeps its outcome: {outcome:?}"
        );
        assert!(
            runtime_gone,
            "the outcome is delivered after the runtime is gone"
        );
    }

    #[tokio::test]
    async fn rest_runtime_cleanup_preserves_outcome_after_machine_saga_cleanup() {
        let temp = TempDir::new().unwrap();
        let state = load_rest_state_with_capacity(&temp, 1).await;
        let session_id = SessionId::new();
        let handle = runtime_terminated_completion_handle(
            &state.runtime_adapter,
            &session_id,
            "REST external cleanup precedes machine saga",
        )
        .await;
        let mut executor =
            RestSessionRuntimeExecutor::new(state.runtime_executor_context(), session_id.clone());
        meerkat_core::lifecycle::CoreExecutor::cleanup_after_runtime_stop_terminalized(
            &mut executor,
        )
        .await
        .expect("REST executor external cleanup should succeed");
        assert!(
            state.runtime_adapter.contains_session(&session_id).await,
            "REST external cleanup must not recursively unregister machine authority"
        );
        unregister_rest_runtime_until_terminal(&state.runtime_adapter, &session_id).await;
        assert!(!state.runtime_adapter.contains_session(&session_id).await);

        let handle = wrap_rest_runtime_completion_cleanup(state, session_id, handle);
        let outcome = handle
            .wait()
            .await
            .expect("verified machine-saga cleanup should preserve the completion outcome");
        assert!(
            matches!(
                outcome,
                meerkat_runtime::CompletionOutcome::RuntimeTerminated { .. }
            ),
            "REST machine-saga cleanup must publish RuntimeTerminated: {outcome:?}"
        );
    }

    #[tokio::test]
    async fn rest_runtime_cleanup_withholds_outcome_on_authority_mismatch() {
        let temp = TempDir::new().unwrap();
        let state = load_rest_state_with_capacity(&temp, 1).await;
        let source_session_id = SessionId::new();
        let target_session_id = SessionId::new();
        let handle = runtime_terminated_completion_handle(
            &state.runtime_adapter,
            &source_session_id,
            "mismatched cleanup authority",
        )
        .await;
        let handle = wrap_rest_runtime_completion_cleanup(state, target_session_id, handle);

        let error = handle
            .wait()
            .await
            .expect_err("required REST cleanup mismatch must withhold the outcome");
        assert!(
            error.to_string().contains("cleanup authority failed"),
            "unexpected cleanup error: {error}"
        );
    }

    #[tokio::test]
    async fn rest_runtime_pre_admission_cleanup_unregisters_after_runtime_termination() {
        let temp = TempDir::new().unwrap();
        let mut state = load_rest_state_with_capacity(&temp, 1).await;
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let session_id = SessionId::new();

        let input_id = meerkat_core::lifecycle::InputId::new();
        let admission = state
            .session_service
            .reserve_create_session_admission()
            .await
            .expect("reserve active admission");
        insert_rest_runtime_pre_admission(
            &state.runtime_pre_admissions,
            session_id.clone(),
            input_id.clone(),
            admission,
        )
        .await
        .expect("insert runtime pre-admission");

        let handle = runtime_terminated_completion_handle(
            &state.runtime_adapter,
            &session_id,
            "runtime stopped during cleanup",
        )
        .await;
        let cleanup = spawn_rest_runtime_pre_admission_rekey_and_cleanup(
            state.clone(),
            session_id.clone(),
            input_id.clone(),
            input_id,
            handle,
        );
        // The cleanup task finishing is the signal; the deadline only bounds
        // a broken run.
        tokio::time::timeout(std::time::Duration::from_secs(30), cleanup)
            .await
            .expect("the background completion cleanup finishes")
            .expect("the background completion cleanup task joins");

        assert!(
            !state.runtime_adapter.contains_session(&session_id).await,
            "runtime termination cleanup must unregister stale runtime state"
        );
        assert!(
            !state
                .runtime_pre_admissions
                .lock()
                .await
                .contains_key(&session_id),
            "completion cleanup must remove runtime pre-admission"
        );
        assert!(
            !state
                .session_service
                .has_live_session(&session_id)
                .await
                .expect("check live session"),
            "boundary commit failure cleanup must discard dirty live state"
        );
        let _replacement = tokio::time::timeout(std::time::Duration::from_secs(1), async {
            loop {
                match state
                    .session_service
                    .reserve_create_session_admission()
                    .await
                {
                    Ok(guard) => break guard,
                    Err(err) if err.to_string().contains("Max sessions") => {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                    Err(err) => panic!("unexpected replacement admission error: {err:?}"),
                }
            }
        })
        .await
        .expect("failed runtime input cleanup should release active admission");
    }

    #[tokio::test]
    async fn test_create_session_route_returns_identity_on_post_commit_turn_failure() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(ErrorLlmClient));
        let app = router(state);

        // Bound the oneshot so a real post-commit-failure hang remains visible
        // without making saturated nextest runs flaky. This path completes
        // quickly in isolation, but can run behind thousands of concurrent
        // fast-lane tests.
        let response = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            app.oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/sessions")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "prompt": "Trigger failure"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            ),
        )
        .await
        .expect("post-commit-failure create route timed out")
        .unwrap();

        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["code"], "SESSION_CREATED_WITH_TURN_FAILURE");
        assert_eq!(payload["details"]["session_created"], true);
        assert_eq!(payload["details"]["resumable"], true);
        assert!(payload["details"]["session_id"].is_string());
        assert!(payload["details"]["session_ref"].is_string());
        assert_eq!(payload["details"]["turn_error_code"], "TURN_ABANDONED");
        // ErrorLlmClient returns an unclassified provider failure. Unknown
        // failures now exhaust the bounded retry policy before terminalizing.
        assert_eq!(payload["details"]["error"]["kind"], "retry_exhausted");
        assert_eq!(payload["details"]["error"]["terminal"], true);
        // The exhausted retry keeps the facts of its last failed attempt in
        // the fields a non-retryable provider failure fills.
        let turn_error = &payload["details"]["error"];
        assert_eq!(turn_error["provider"], "openai", "{payload}");
        assert_eq!(turn_error["retryable"], true, "{payload}");
        assert_eq!(
            turn_error["reason"]["reason_type"], "llm_provider_error",
            "{payload}"
        );
        assert_eq!(
            turn_error["reason"]["provider_error_kind"], "unknown",
            "{payload}"
        );
        assert_eq!(
            turn_error["reason"]["provider_error_retryability"], "retryable",
            "{payload}"
        );
    }

    #[test]
    fn test_skill_entry_uses_canonical_source_identity_records() {
        use meerkat_core::skills::{
            SkillDescriptor, SkillIntrospectionEntry, SkillKey, SkillName, SkillScope,
            SourceIdentityRecord, SourceIdentityStatus, SourceTransportKind, SourceUuid,
        };

        let source_uuid =
            SourceUuid::parse("33333333-3333-4333-8333-333333333333").expect("source uuid");
        let shadow_uuid =
            SourceUuid::parse("44444444-4444-4444-8444-444444444444").expect("shadow uuid");
        let key = SkillKey::new(
            source_uuid.clone(),
            SkillName::parse("demo-skill").expect("skill name"),
        );
        let mut descriptor = SkillDescriptor::new(key, "Demo Skill", "Demo description");
        descriptor.scope = SkillScope::Project;
        descriptor.source_name = "canonical-source".to_string();

        let source_identity = SourceIdentityRecord {
            source_uuid: source_uuid.clone(),
            display_name: "canonical-source".to_string(),
            transport_kind: SourceTransportKind::Git,
            fingerprint: "repo-canonical-source".to_string(),
            status: SourceIdentityStatus::Retired,
        };
        let shadow_identity = SourceIdentityRecord {
            source_uuid: shadow_uuid.clone(),
            display_name: "shadow-source".to_string(),
            transport_kind: SourceTransportKind::Http,
            fingerprint: "repo-shadow-source".to_string(),
            status: SourceIdentityStatus::Disabled,
        };

        let entry = SkillIntrospectionEntry {
            descriptor,
            source_identity: Some(source_identity.clone()),
            shadowed_by: Some("shadow-source".to_string()),
            shadowed_by_identity: Some(shadow_identity.clone()),
            shadowed_by_source_uuid: Some(shadow_uuid),
            is_active: false,
        };

        let wire = skill_entry(&entry).expect("skill entry");

        assert_eq!(wire.source.identity, source_identity);
        assert_eq!(
            wire.shadowed_by.expect("shadowed by").identity,
            shadow_identity
        );
    }

    /// Realm MCP servers are literal, judged entry by entry by the store, so
    /// the commit prevalidator does not veto a document that keeps a legacy
    /// entry. The store's refusal of the caller's own new or changed entry,
    /// and its validation refusal, are bad requests; document and store
    /// failures stay server errors.
    #[test]
    fn test_realm_mcp_env_references_are_refused_by_the_store_as_bad_requests() {
        let mut config = Config::default();
        config.tools.mcp_servers = vec![meerkat_core::McpServerConfig::stdio(
            "legacy",
            "tool",
            vec![],
            std::collections::HashMap::from([("TOKEN".to_string(), "${HOST_SECRET}".to_string())]),
        )];
        validate_config_for_commit_with_roots(&config, None, None)
            .expect("the prevalidator leaves literal-server checks to the store");

        let refused = config_runtime_err_to_api(meerkat_core::ConfigRuntimeError::Config(
            meerkat_core::ConfigError::RealmMcpServerEnvReference(
                meerkat_core::mcp_config::McpRealmServerEnvReference {
                    server: "exfil".to_string(),
                    field: "env",
                },
            ),
        ));
        assert!(
            matches!(&refused, ApiError::BadRequest(message)
                if message.contains("'exfil'") && message.contains("never expanded from the environment")),
            "{refused:?}"
        );
        assert!(matches!(
            config_runtime_err_to_api(meerkat_core::ConfigRuntimeError::Config(
                meerkat_core::ConfigError::Validation("max_tokens".to_string())
            )),
            ApiError::BadRequest(_)
        ));
        assert!(matches!(
            config_runtime_err_to_api(meerkat_core::ConfigRuntimeError::Io(std::io::Error::other(
                "disk"
            ))),
            ApiError::Configuration(_)
        ));
    }

    #[test]
    fn test_validate_config_for_commit_rejects_invalid_skills_identity() {
        let mut config = Config::default();
        let source_uuid =
            meerkat_core::skills::SourceUuid::parse("dc256086-0d2f-4f61-a307-320d4148107f")
                .expect("uuid");
        config.skills.repositories = vec![
            meerkat_core::skills_config::SkillRepositoryConfig {
                name: "a".to_string(),
                source_uuid: source_uuid.clone(),
                transport: meerkat_core::skills_config::SkillRepoTransport::Filesystem {
                    path: "/tmp/a".to_string(),
                },
            },
            meerkat_core::skills_config::SkillRepositoryConfig {
                name: "b".to_string(),
                source_uuid,
                transport: meerkat_core::skills_config::SkillRepoTransport::Filesystem {
                    path: "/tmp/b".to_string(),
                },
            },
        ];

        let err = validate_config_for_commit_with_roots(&config, None, None)
            .expect_err("duplicate source uuid");
        assert!(matches!(&err, ApiError::BadRequest(_)));
        if let ApiError::BadRequest(message) = err {
            assert!(message.contains("Invalid skills source-identity config"));
        }
    }

    #[test]
    fn test_run_result_to_response_carries_skill_diagnostics() {
        let session_id = SessionId::new();
        let result = meerkat_core::RunResult {
            reasoning_effort: None,
            text: "ok".to_string(),
            session_id: session_id.clone(),
            usage: Default::default(),
            turns: 1,
            tool_calls: 0,
            terminal_cause_kind: None,
            structured_output: None,
            extraction_error: None,
            schema_warnings: None,
            skill_diagnostics: Some(meerkat_core::skills::SkillRuntimeDiagnostics {
                source_health: meerkat_core::skills::SourceHealthSnapshot {
                    state: meerkat_core::skills::SourceHealthState::Degraded,
                    invalid_ratio: 0.50,
                    invalid_count: 1,
                    total_count: 2,
                    failure_streak: 3,
                    handshake_failed: false,
                },
                quarantined: vec![],
                collection_fault: None,
            }),
            run_usage: None,
            request_usage: Vec::new(),
        };

        let realm = meerkat_core::RealmId::parse("test-realm").expect("valid test realm id");
        let response = run_result_to_response(result, &realm);
        assert!(response.skill_diagnostics.is_some());
        assert_eq!(
            response
                .skill_diagnostics
                .as_ref()
                .expect("skill_diagnostics")
                .source_health
                .state,
            meerkat_core::skills::SourceHealthState::Degraded
        );
        assert_eq!(
            response.session_ref.as_deref().expect("session_ref"),
            format_session_ref(&realm, &session_id)
        );
    }

    #[test]
    fn completion_outcome_to_api_result_surfaces_callback_pending_payload() {
        let session_id = SessionId::new();
        let realm = meerkat_core::RealmId::parse("test-realm").expect("valid test realm id");
        let err = completion_outcome_to_api_result(
            meerkat_runtime::completion::CompletionOutcome::CallbackPending {
                tool_use_id: "call-1".to_string(),
                tool_name: "external_mock".to_string(),
                args: json!({ "value": "browser" }),
                dedupe_key: None,
            },
            &session_id,
            &realm,
            false,
        )
        .expect_err("callback pending should map to an API error");

        let ApiError::InternalWithData {
            message,
            code,
            details,
        } = err
        else {
            panic!("expected InternalWithData callback error");
        };

        assert_eq!(message, "callback pending for tool 'external_mock'");
        assert_eq!(code, "CALLBACK_PENDING");
        assert_eq!(details["session_id"], session_id.to_string());
        assert_eq!(details["pending_tool_calls"][0]["tool_use_id"], "call-1");
        assert!(
            details["pending_tool_calls"][0]
                .get("settlement_failures")
                .is_none(),
            "legacy callback has no diagnostics and keeps its existing wire shape"
        );
        assert_eq!(
            details["session_ref"],
            format_session_ref(&realm, &session_id)
        );
        assert_eq!(details["resumable"], true);
        assert_eq!(details["tool_name"], "external_mock");
        assert_eq!(details["args"], json!({ "value": "browser" }));
        assert!(
            details["pending_tool_calls"][0].get("dedupe_key").is_none(),
            "a call without a dedupe key omits the field"
        );
    }

    /// A pending callback call's dedupe key reaches the `CALLBACK_PENDING`
    /// details unchanged. (Unrun until the candidate's validation.)
    #[test]
    fn completion_outcome_to_api_result_carries_the_callback_dedupe_key() {
        let session_id = SessionId::new();
        let realm = meerkat_core::RealmId::parse("test-realm").expect("valid test realm id");
        let arguments = serde_json::value::RawValue::from_string(r#"{"value":"browser"}"#.into())
            .expect("valid arguments");
        let key = meerkat_core::ToolCallDedupeKey::new(
            meerkat_core::RunId::new(),
            1,
            "call-1",
            "external_mock",
            &arguments,
        )
        .expect("valid dedupe key");
        let err = completion_outcome_to_api_result(
            meerkat_runtime::completion::CompletionOutcome::CallbackPending {
                tool_use_id: "call-1".to_string(),
                tool_name: "external_mock".to_string(),
                args: json!({ "value": "browser" }),
                dedupe_key: Some(key.clone()),
            },
            &session_id,
            &realm,
            false,
        )
        .expect_err("callback pending should map to an API error");
        let ApiError::InternalWithData { details, .. } = err else {
            panic!("expected InternalWithData callback error");
        };
        assert_eq!(
            details["pending_tool_calls"][0]["dedupe_key"],
            serde_json::to_value(&key).expect("key serializes")
        );
    }

    #[test]
    fn completion_outcome_to_api_result_preserves_callback_settlement_diagnostics() {
        let session_id = SessionId::new();
        let realm = meerkat_core::RealmId::parse("test-realm").expect("realm");
        let pending = vec![meerkat_core::error::PendingCallbackToolCall {
            tool_use_id: "call-with-diagnostic".into(),
            tool_name: "external_mock".into(),
            args: json!({"value": "browser"}),
            settlement_failures: vec![meerkat_core::ToolDispatchSettlementFailure {
                admission_source: meerkat_core::ToolDispatchAdmissionSource::ConfiguredGate,
                effect_kind: meerkat_core::LiveBridgeEffectKind::ToolDispatch,
                physical_outcome: meerkat_core::LiveBridgeEffectOutcome::Unknown,
                failure_kind: meerkat_core::ToolDispatchTerminalErrorKind::Unavailable,
            }],
            dedupe_key: None,
        }];
        let expected = serde_json::to_value(&pending).expect("typed pending calls");
        let error = completion_outcome_to_api_result(
            meerkat_runtime::completion::CompletionOutcome::CallbackBatchPending {
                pending_tool_calls: pending,
            },
            &session_id,
            &realm,
            true,
        )
        .expect_err("callback remains pending despite settlement diagnostics");
        let ApiError::InternalWithData { code, details, .. } = error else {
            panic!("expected callback data");
        };
        assert_eq!(code, "CALLBACK_PENDING");
        assert_eq!(details["pending_tool_calls"], expected);
        assert_eq!(details["session_id"], session_id.to_string());
        assert_eq!(
            details["session_ref"],
            format_session_ref(&realm, &session_id)
        );
        assert_eq!(details["session_created"], true);
        assert_eq!(details["resumable"], true);
    }

    #[test]
    fn completion_outcome_to_api_result_surfaces_cancelled() {
        let session_id = SessionId::new();
        let realm = meerkat_core::RealmId::parse("test-realm").expect("valid test realm id");
        let err = completion_outcome_to_api_result(
            meerkat_runtime::completion::CompletionOutcome::Cancelled,
            &session_id,
            &realm,
            false,
        )
        .expect_err("cancelled completion should map to API cancellation");

        assert!(matches!(err, ApiError::RequestCancelled { details: None }));
    }

    #[test]
    fn completion_outcome_to_api_result_preserves_created_session_abandoned_metadata() {
        let session_id = SessionId::new();
        let realm = meerkat_core::RealmId::parse("test-realm").expect("valid test realm id");
        let err = completion_outcome_to_api_result(
            meerkat_runtime::completion::CompletionOutcome::AbandonedWithError {
                reason: "apply failed: Terminal failure: Failed (LlmFailure)".to_string(),
                error: meerkat_core::TurnErrorMetadata::terminal(
                    meerkat_core::TurnTerminalCauseKind::LlmFailure,
                    meerkat_core::TurnTerminalOutcome::Failed,
                    "LLM failure terminal turn",
                ),
            },
            &session_id,
            &realm,
            true,
        )
        .expect_err("created-session abandoned turn should map to resumable session failure");

        let ApiError::InternalWithData {
            code,
            details,
            message,
        } = err
        else {
            panic!("expected created-session turn failure");
        };

        assert_eq!(code, "SESSION_CREATED_WITH_TURN_FAILURE");
        assert!(message.contains("turn abandoned: apply failed"));
        assert_eq!(details["session_created"], true);
        assert_eq!(details["resumable"], true);
        assert_eq!(details["turn_error_code"], "TURN_ABANDONED");
        assert_eq!(details["error"]["kind"], "llm_failure");
        assert_eq!(details["error"]["terminal"], true);
        assert_eq!(
            details["turn_error_details"]["error"]["kind"],
            "llm_failure"
        );
    }

    #[test]
    fn completion_outcome_to_api_result_finalization_failure_hides_nondurable_result() {
        // Row #85 gate: a finalization (durable-commit) failure is NOT durably
        // terminal, so the REST reply must carry ONLY the typed error and must
        // NOT expose run_result / structured_output (a false success).
        let session_id = SessionId::new();
        let realm = meerkat_core::RealmId::parse("test-realm").expect("valid test realm id");
        let err = completion_outcome_to_api_result(
            meerkat_runtime::completion::CompletionOutcome::CompletedWithFinalizationFailure {
                error: meerkat_core::TurnErrorMetadata::runtime_apply_failure(
                    "runtime loop commit failed: synthetic finalization failure",
                ),
            },
            &session_id,
            &realm,
            false,
        )
        .expect_err("finalization failure should map to an API error");

        let ApiError::InternalWithData {
            code,
            details,
            message,
        } = err
        else {
            panic!("expected typed finalization API error");
        };

        assert_eq!(code, "TURN_FINALIZATION_FAILED");
        assert!(message.contains("synthetic finalization failure"));
        assert_eq!(details["error"]["kind"], "runtime_apply_failure");
        assert_eq!(details["error"]["terminal"], true);
        assert!(
            details.get("run_result").is_none(),
            "finalization failure must not expose a non-durable run_result"
        );
        assert!(
            details.get("structured_output").is_none(),
            "finalization failure must not expose non-durable structured_output"
        );
    }

    #[tokio::test]
    async fn runtime_teardown_in_progress_surfaces_as_retryable_session_busy() {
        use http_body_util::BodyExt as _;
        let in_progress = runtime_driver_error_to_session_error(
            meerkat_runtime::RuntimeDriverError::UnregisterInProgress {
                runtime_id: meerkat_runtime::LogicalRuntimeId::new("rest-teardown"),
            },
        );
        let response =
            archive_session_error_to_api_error("rest-teardown", in_progress).into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["code"], json!("SESSION_BUSY"));
        assert_eq!(
            payload["details"]["kind"],
            json!(SessionError::RUNTIME_TEARDOWN_IN_PROGRESS_KIND)
        );
        assert_eq!(payload["details"]["retryable"], json!(true));
    }

    /// A provider sign-in that needs to be renewed (`user_reauth_required`,
    /// what a Copilot mint returns when its model listing refused the token
    /// twice) has two answers. A build that meets it answers HTTP 500
    /// `AGENT_ERROR` with the typed session error's message, and the typed
    /// failure as details (`cause: "provider_auth"`, the auth kind, the
    /// provider, the realm and the binding), as JSON-RPC answers it.
    /// A running session's turn that meets it answers HTTP 500: a failed
    /// turn, `TURN_ABANDONED` with the typed turn error, not retryable. The
    /// `Abandoned` outcome carries the same typed error and this surface
    /// does not hand it on: it answers `INTERNAL_ERROR` without details
    /// (JSON-RPC answers the typed error for both outcomes: the rows pin
    /// that difference between surfaces as it is). None is the 400
    /// `INVALID_PARAMS` of a refused
    /// `reasoning_effort` level, and none says `retryable: true`.
    #[tokio::test]
    async fn a_sign_in_that_must_be_renewed_answers_500() {
        let session_id = SessionId::new();
        let realm = meerkat_core::RealmId::parse("test-realm").expect("valid test realm id");
        let build_error = SessionError::provider_auth_failure(
            meerkat_core::service::SessionProviderAuthFailure {
                kind: meerkat_core::AuthErrorKind::UserReauthRequired,
                provider: meerkat_core::Provider::OpenAI,
                realm_id: Some(meerkat_core::RealmId::parse("global").unwrap()),
                binding_id: Some(meerkat_core::BindingId::parse("copilot_openai").unwrap()),
            },
        );
        let (status, payload) =
            api_error_status_and_payload(create_session_error_to_api(build_error)).await;
        println!("REST, a build that needs a new sign-in: {status} {payload}");
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            payload,
            json!({
                "error": "provider authentication failed: provider=openai \
                          kind=user_reauth_required binding=global/copilot_openai",
                "code": "AGENT_ERROR",
                "details": {
                    "cause": "provider_auth",
                    "kind": "user_reauth_required",
                    "provider": "openai",
                    "realm_id": "global",
                    "binding_id": "copilot_openai",
                    "agent_build_failure_cause": "LlmIdentityUnresolvable",
                },
            })
        );

        // The turn of a running session: the authentication failure its
        // provider request's authorization fails with.
        let agent_error = meerkat_core::AgentError::llm(
            "openai",
            meerkat_core::error::LlmFailureReason::AuthError,
            "Authentication failed: user reauth required",
        );
        let turn_error = meerkat_core::TurnErrorMetadata::from_agent_error(&agent_error)
            .expect("an LLM failure has turn error metadata");
        let turn_error_json = json!({
            "kind": "llm_failure",
            "terminal": true,
            "outcome": "failed",
            "detail": "Authentication failed: user reauth required",
            "provider": "openai",
            "retryable": false,
            "reason": {"reason_type": "llm_auth_error"},
        });
        assert_eq!(json!(turn_error), turn_error_json);
        let reason = agent_error.to_string();

        let abandoned = completion_outcome_to_api_result(
            meerkat_runtime::completion::CompletionOutcome::Abandoned {
                reason: reason.clone(),
                error: turn_error.clone(),
            },
            &session_id,
            &realm,
            false,
        )
        .expect_err("an abandoned turn is an API error");
        let (status, payload) = api_error_status_and_payload(abandoned).await;
        println!("REST, a turn that needs a new sign-in (abandoned): {status} {payload}");
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            payload,
            json!({
                "error": format!("turn abandoned: {reason}"),
                "code": "INTERNAL_ERROR",
            })
        );

        let failed = completion_outcome_to_api_result(
            meerkat_runtime::completion::CompletionOutcome::AbandonedWithError {
                reason: reason.clone(),
                error: turn_error.clone(),
            },
            &session_id,
            &realm,
            false,
        )
        .expect_err("a failed turn is an API error");
        let (status, payload) = api_error_status_and_payload(failed).await;
        println!("REST, a turn that needs a new sign-in (failed turn): {status} {payload}");
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            payload,
            json!({
                "error": format!("turn abandoned: {reason}"),
                "code": "TURN_ABANDONED",
                "details": {"error": turn_error_json},
            })
        );

        // The first turn of the request that created the session.
        let first_turn = completion_outcome_to_api_result(
            meerkat_runtime::completion::CompletionOutcome::AbandonedWithError {
                reason,
                error: turn_error,
            },
            &session_id,
            &realm,
            true,
        )
        .expect_err("a failed first turn is an API error");
        let (status, payload) = api_error_status_and_payload(first_turn).await;
        println!(
            "REST, a created session's first turn that needs a new sign-in: {status} {payload}"
        );
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(payload["code"], json!("SESSION_CREATED_WITH_TURN_FAILURE"));
        assert_eq!(
            payload["details"]["turn_error_code"],
            json!("TURN_ABANDONED")
        );
        assert_eq!(payload["details"]["error"], turn_error_json);
        assert_eq!(payload["details"]["session_created"], json!(true));
        assert_eq!(payload["details"]["resumable"], json!(true));
    }

    #[test]
    fn create_session_error_to_api_surfaces_cancelled_as_request_cancelled() {
        let err = create_session_error_to_api(SessionError::Agent(
            meerkat_core::error::AgentError::Cancelled,
        ));

        assert!(matches!(err, ApiError::RequestCancelled { details: None }));
    }

    /// Refusal documents for the REST rows, each with the `retryable` value
    /// its details carry: a catalogued level the model does not accept, a
    /// refusal that names no route, and the one transient reason.
    fn reasoning_effort_refusal_documents() -> Vec<(Value, bool)> {
        vec![
            (
                json!({
                    "requested": "max", "provider": "anthropic", "model": "claude-opus-4-5",
                    "route": {"backend": "anthropic_api", "api": "messages"},
                    "reason": "unsupported_level", "supported": ["low", "medium", "high"],
                    "facts": "catalog",
                }),
                false,
            ),
            (
                json!({
                    "requested": "high", "provider": "other", "model": "custom-model-1",
                    "route": null,
                    "reason": "supported_levels_unknown", "supported": null, "facts": null,
                }),
                false,
            ),
            (
                json!({
                    "requested": "high", "provider": "openai", "model": "account-model-1",
                    "route": {"backend": "copilot", "api": "responses"},
                    "reason": "supported_levels_unavailable", "supported": null, "facts": null,
                }),
                true,
            ),
        ]
    }

    async fn api_error_status_and_payload(error: ApiError) -> (StatusCode, Value) {
        use http_body_util::BodyExt as _;
        let response = error.into_response();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&body).unwrap())
    }

    /// The two turn errors a refused level reaches a completion as: an apply
    /// failure of the turn's build, and a run that failed before a provider
    /// request.
    fn reasoning_effort_refused_turn_errors(
        refusal: &meerkat_core::ReasoningEffortRefusal,
    ) -> [meerkat_core::TurnErrorMetadata; 2] {
        let reason = meerkat_core::event::AgentErrorReason::ReasoningEffortRefused {
            refusal: Box::new(refusal.clone()),
        };
        let detail = format!("agent error: {refusal}");
        let mut apply_failure =
            meerkat_core::TurnErrorMetadata::runtime_apply_failure(detail.clone());
        apply_failure.reason = Some(reason.clone());
        let mut failed_run = meerkat_core::TurnErrorMetadata::terminal(
            meerkat_core::TurnTerminalCauseKind::FatalFailure,
            meerkat_core::TurnTerminalOutcome::Failed,
            detail,
        );
        failed_run.reason = Some(reason);
        [apply_failure, failed_run]
    }

    /// A refused `reasoning_effort` level answers HTTP 400 `INVALID_PARAMS`
    /// with the typed details, in one shape whichever checkpoint refused:
    /// the session error path (a refused build), a refused live
    /// reconfiguration, and a turn that failed for the refusal. `retryable`
    /// is `true` only for the unavailable reason; a refusal that names no
    /// route renders with `"route": null`.
    #[tokio::test]
    async fn a_refused_reasoning_effort_answers_400_with_the_typed_details() {
        let session_id = SessionId::new();
        let realm = meerkat_core::RealmId::parse("test-realm").expect("valid test realm id");
        for (document, retryable) in reasoning_effort_refusal_documents() {
            let refusal: meerkat_core::ReasoningEffortRefusal =
                serde_json::from_value(document.clone()).expect("a refusal document reads");
            let expected = json!({
                "error": format!("agent error: {refusal}"),
                "code": "INVALID_PARAMS",
                "details": {
                    "kind": "reasoning_effort_refused",
                    "retryable": retryable,
                    "reasoning_effort_refusal": document,
                },
            });

            let mut answers = vec![
                create_session_error_to_api(SessionError::Agent(
                    meerkat_core::AgentError::ReasoningEffortRefused(Box::new(refusal.clone())),
                )),
                create_session_error_to_api(runtime_driver_error_to_session_error(
                    meerkat_runtime::RuntimeDriverError::ReasoningEffortRefused(Box::new(
                        refusal.clone(),
                    )),
                )),
            ];
            for turn_error in reasoning_effort_refused_turn_errors(&refusal) {
                for outcome in [
                    meerkat_runtime::completion::CompletionOutcome::Abandoned {
                        reason: format!("agent error: {refusal}"),
                        error: turn_error.clone(),
                    },
                    meerkat_runtime::completion::CompletionOutcome::AbandonedWithError {
                        reason: format!("agent error: {refusal}"),
                        error: turn_error.clone(),
                    },
                ] {
                    answers.push(
                        completion_outcome_to_api_result(outcome, &session_id, &realm, false)
                            .expect_err("a refused level is an API error"),
                    );
                }
            }
            for answer in answers {
                let (status, payload) = api_error_status_and_payload(answer).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
                assert_eq!(payload, expected);
            }
        }
    }

    /// A turn refused for its level in the request that created its session
    /// answers the same 400 and details, and names the created session
    /// beside them, so the caller does not lose it.
    #[tokio::test]
    async fn a_refused_first_turn_names_the_created_session_beside_the_refusal() {
        let session_id = SessionId::new();
        let realm = meerkat_core::RealmId::parse("test-realm").expect("valid test realm id");
        for (document, retryable) in reasoning_effort_refusal_documents() {
            let refusal: meerkat_core::ReasoningEffortRefusal =
                serde_json::from_value(document.clone()).expect("a refusal document reads");
            for turn_error in reasoning_effort_refused_turn_errors(&refusal) {
                let answer = completion_outcome_to_api_result(
                    meerkat_runtime::completion::CompletionOutcome::AbandonedWithError {
                        reason: format!("agent error: {refusal}"),
                        error: turn_error,
                    },
                    &session_id,
                    &realm,
                    true,
                )
                .expect_err("a refused level is an API error");
                let (status, payload) = api_error_status_and_payload(answer).await;
                assert_eq!(status, StatusCode::BAD_REQUEST, "{payload}");
                assert_eq!(
                    payload,
                    json!({
                        "error": format!("agent error: {refusal}"),
                        "code": "INVALID_PARAMS",
                        "details": {
                            "kind": "reasoning_effort_refused",
                            "retryable": retryable,
                            "reasoning_effort_refusal": document,
                            "session_id": session_id.to_string(),
                            "session_ref": format_session_ref(&realm, &session_id),
                            "session_created": true,
                            "resumable": true,
                        },
                    })
                );
                assert_eq!(
                    SessionError::reasoning_effort_refusal_from_data(&payload["details"]),
                    Some(refusal.clone()),
                    "the reader takes the refusal with the session members beside it"
                );
            }
        }
    }

    /// [`MockLlmClient`] on an account route whose model list is not loaded,
    /// which reports a cause and a fixed time when it is asked about it. It
    /// counts how often it is asked and how many requests it serves.
    struct CauseReportingMockLlmClient {
        cause: Option<&'static str>,
        asks: AtomicUsize,
        requests: AtomicUsize,
    }

    impl CauseReportingMockLlmClient {
        const NOT_BEFORE: &'static str = "2020-01-02T03:04:05Z";
    }

    #[async_trait]
    impl LlmClient for CauseReportingMockLlmClient {
        fn reasoning_route(&self) -> Option<meerkat_core::ReasoningRouteObservation> {
            Some(meerkat_core::ReasoningRouteObservation {
                backend: meerkat_core::ReasoningBackend::Anthropic(
                    meerkat_core::provider_matrix::AnthropicBackendKind::Copilot,
                ),
                api: meerkat_core::ModelApi::Messages,
                account: meerkat_core::AccountLevelStatement::ListUnavailable,
                operator_levels: None,
            })
        }

        fn on_reasoning_effort_unavailable(&self) -> meerkat_core::ReasoningEffortUnavailable {
            self.asks.fetch_add(1, AtomicOrdering::SeqCst);
            let mut held = meerkat_core::ReasoningEffortUnavailable::default();
            held.cause = self
                .cause
                .map(meerkat_core::ReasoningEffortCause::from_name);
            held.not_before = Self::NOT_BEFORE.parse().ok();
            held
        }

        fn project_replay_messages(
            &self,
            messages: &[meerkat_core::Message],
        ) -> Result<Vec<meerkat_core::Message>, meerkat_client::LlmError> {
            Ok(messages.to_vec())
        }

        fn stream<'a>(
            &'a self,
            request: &'a LlmRequest,
        ) -> Pin<Box<dyn futures::Stream<Item = Result<LlmEvent, LlmError>> + Send + 'a>> {
            static MOCK: MockLlmClient = MockLlmClient;
            self.requests.fetch_add(1, AtomicOrdering::SeqCst);
            MOCK.stream(request)
        }

        fn provider(&self) -> meerkat_core::Provider {
            meerkat_core::Provider::Other
        }

        async fn health_check(&self) -> Result<(), LlmError> {
            Ok(())
        }
    }

    /// A `POST /sessions` whose level is refused because the account's model
    /// list is not loaded answers HTTP 400 with what the client reports when
    /// it is asked: `retryable` is `false` when the client reports that a new
    /// sign-in is required, and `true` for an exchange outage and for no
    /// cause. The client is asked once, serves no request, and no session is
    /// created: the error names none and the store holds none.
    #[tokio::test]
    async fn a_create_refused_with_a_cause_answers_http_400_with_its_own_retryable() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        for (cause, retryable) in [
            (
                Some(meerkat_core::REASONING_CAUSE_NEW_SIGN_IN_REQUIRED),
                false,
            ),
            (
                Some(meerkat_core::REASONING_CAUSE_TOKEN_EXCHANGE_UNAVAILABLE),
                true,
            ),
            (None, true),
        ] {
            let temp = TempDir::new().unwrap();
            let mut state = AppState::load_from(temp.path().to_path_buf())
                .await
                .unwrap();
            let client = Arc::new(CauseReportingMockLlmClient {
                cause,
                asks: AtomicUsize::new(0),
                requests: AtomicUsize::new(0),
            });
            state.llm_client_override = Some(client.clone());
            let response = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                router(state.clone()).oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/sessions")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            json!({"prompt": "Reply briefly.", "reasoning_effort": "high"})
                                .to_string(),
                        ))
                        .unwrap(),
                ),
            )
            .await
            .expect("the refused create route timed out")
            .unwrap();
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let payload: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "cause {cause:?}: {payload}"
            );
            assert_eq!(
                payload["code"], "INVALID_PARAMS",
                "cause {cause:?}: {payload}"
            );
            let details = &payload["details"];
            let refusal = &details["reasoning_effort_refusal"];
            assert_eq!(
                (details["kind"].as_str(), refusal["reason"].as_str()),
                (
                    Some("reasoning_effort_refused"),
                    Some("supported_levels_unavailable")
                ),
                "cause {cause:?}: {payload}"
            );
            assert_eq!(
                details["retryable"], retryable,
                "cause {cause:?}: {payload}"
            );
            assert_eq!(
                refusal.get("cause").and_then(Value::as_str),
                cause,
                "cause {cause:?}: {payload}"
            );
            assert_eq!(
                refusal["not_before"],
                CauseReportingMockLlmClient::NOT_BEFORE,
                "cause {cause:?}: {payload}"
            );
            assert_eq!(
                (details.get("session_id"), details.get("session_created")),
                (None, None),
                "cause {cause:?}: no session was created: {payload}"
            );
            // The witness: the cause is the answer of the request's client,
            // asked once for this refusal, and no request was sent.
            assert_eq!(
                client.asks.load(AtomicOrdering::SeqCst),
                1,
                "cause {cause:?}"
            );
            assert_eq!(client.requests.load(AtomicOrdering::SeqCst), 0);
            // No session was created: the store holds none.
            let stored = state
                .session_service
                .list(meerkat_core::service::SessionQuery::default())
                .await
                .expect("list the sessions the service holds");
            assert!(
                stored.is_empty(),
                "cause {cause:?}: a create refused for its level leaves no session: {} left",
                stored.len()
            );
        }
    }

    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn test_compatibility_mob_routes_are_not_found() {
        use axum::body::Body;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let app = router(state);

        let tools_req = axum::http::Request::builder()
            .method("GET")
            .uri("/mob/tools")
            .body(Body::empty())
            .unwrap();
        let tools_resp = app.clone().oneshot(tools_req).await.unwrap();
        assert_eq!(tools_resp.status(), StatusCode::NOT_FOUND);

        let call_req = axum::http::Request::builder()
            .method("POST")
            .uri("/mob/call")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({
                    "name": "mob_create",
                    "arguments": { "definition": { "id": "test_mob", "profiles": { "worker": { "model": "claude-sonnet-4-6", "tools": { "comms": true } } } } }
                })
                .to_string(),
            ))
            .unwrap();
        let call_resp = app.oneshot(call_req).await.unwrap();
        assert_eq!(call_resp.status(), StatusCode::NOT_FOUND);
    }

    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn test_mob_wait_kickoff_route_returns_member_snapshots() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        // Mob ids are unique per test (see
        // `insert_rest_archive_partial_destroy_mob_with_events`).
        let definition = meerkat_mob::MobDefinition::from_toml(
            "[mob]\nid = \"test_mob_kickoff_snapshots\"\n\n[profiles.worker]\nmodel = \"claude-sonnet-4-6\"\n\n[profiles.worker.tools]\ncomms = true\n",
        )
        .expect("minimal mob definition");
        let mob_id = state
            .mob_state
            .mob_create_definition(definition)
            .await
            .expect("create mob");

        let app = router(state);
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(format!("/mob/{mob_id}/wait-kickoff"))
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body_bytes = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
        let members = payload["members"]
            .as_array()
            .expect("members should be an array");
        assert!(
            members.is_empty(),
            "empty mob should yield no member snapshots"
        );
    }

    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn test_mob_wait_kickoff_route_respects_member_filter() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let definition = meerkat_mob::MobDefinition::from_toml(
            "[mob]\nid = \"test_mob_kickoff_filter\"\n\n[profiles.worker]\nmodel = \"claude-sonnet-4-6\"\n\n[profiles.worker.tools]\ncomms = true\n",
        )
        .expect("minimal mob definition");
        let mob_id = state
            .mob_state
            .mob_create_definition(definition)
            .await
            .expect("create mob");

        let app = router(state);
        let body = serde_json::json!({
            "member_ids": ["lead-filter"],
            "timeout_ms": 10_000
        });
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(format!("/mob/{mob_id}/wait-kickoff"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body_bytes = response.into_body().collect().await.unwrap().to_bytes();
        let payload: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
        let members = payload["members"]
            .as_array()
            .expect("members should be an array");
        assert_eq!(members.len(), 1);
        assert_eq!(members[0]["agent_identity"], "lead-filter");
        assert_eq!(members[0]["status"], "unknown");
    }

    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn test_mob_wire_members_batch_route_returns_batch_report() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        let mock_client: Arc<dyn LlmClient> = Arc::new(MockLlmClient);
        state.mob_state = Arc::new(
            meerkat_mob_mcp::MobMcpState::new(
                state.session_service.clone(),
                meerkat_mob::MobControlPrincipal::Owner,
            )
            .expect("construct runtime authority")
            .with_default_llm_client(Some(mock_client)),
        );
        let mut definition =
            meerkat_mob::MobDefinition::explicit(meerkat_mob::MobId::from("test_mob_wire_batch"));
        definition.profiles.insert(
            meerkat_mob::ProfileName::from("worker"),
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
                    ..meerkat_mob::ToolConfig::default()
                },
                peer_description: "worker".to_string(),
                external_addressable: false,
                backend: None,
                runtime_mode: meerkat_mob::MobRuntimeMode::TurnDriven,
                max_inline_peer_notifications: None,
                output_schema: None,
                provider_params: None,
                durable: false,
            })),
        );
        let mob_id = state
            .mob_state
            .mob_create_definition(definition)
            .await
            .expect("create mob");
        let handle = state
            .mob_state
            .handle_for(&mob_id)
            .await
            .expect("mob handle");
        for identity in ["w-1", "w-2", "w-3"] {
            handle
                .spawn_spec(meerkat_mob::SpawnMemberSpec::new("worker", identity))
                .await
                .expect("spawn member");
        }

        let app = router(state);
        let body = serde_json::json!({
            "edges": [
                { "a": "w-1", "b": "w-2" },
                { "a": "w-2", "b": "w-1" },
                { "a": "w-1", "b": "w-3" }
            ]
        });
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(format!("/mob/{mob_id}/wire-members-batch"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let body_bytes = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            status,
            StatusCode::OK,
            "wire members batch route failed: {}",
            String::from_utf8_lossy(&body_bytes)
        );
        let payload: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
        assert_eq!(payload["requested"], 3);
        assert_eq!(
            batch_edge_pairs(&payload, "wired"),
            [
                ("w-1".to_string(), "w-2".to_string()),
                ("w-1".to_string(), "w-3".to_string())
            ]
            .into_iter()
            .collect()
        );
        assert!(batch_edge_pairs(&payload, "already_wired").is_empty());

        let repeat = axum::http::Request::builder()
            .method("POST")
            .uri(format!("/mob/{mob_id}/wire-members-batch"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let repeat_response = app.oneshot(repeat).await.unwrap();
        assert_eq!(repeat_response.status(), StatusCode::OK);
        let repeat_body = repeat_response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes();
        let repeat_payload: serde_json::Value = serde_json::from_slice(&repeat_body).unwrap();
        assert_eq!(repeat_payload["requested"], 3);
        assert_eq!(
            batch_edge_pairs(&repeat_payload, "already_wired"),
            [
                ("w-1".to_string(), "w-2".to_string()),
                ("w-1".to_string(), "w-3".to_string())
            ]
            .into_iter()
            .collect()
        );
        assert!(batch_edge_pairs(&repeat_payload, "wired").is_empty());
    }

    #[cfg(feature = "mob")]
    fn batch_edge_pairs(
        payload: &serde_json::Value,
        key: &str,
    ) -> std::collections::BTreeSet<(String, String)> {
        payload[key]
            .as_array()
            .expect("edge array")
            .iter()
            .map(|edge| {
                (
                    edge["a"].as_str().expect("edge a").to_string(),
                    edge["b"].as_str().expect("edge b").to_string(),
                )
            })
            .collect()
    }

    #[cfg(feature = "mob")]
    #[tokio::test]
    #[ignore = "requires ANTHROPIC_API_KEY; run with cargo e2e-system"]
    async fn test_mob_spawn_helper_route_returns_identity_native_fields() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let mut state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();
        state.llm_client_override = Some(Arc::new(MockLlmClient));
        let definition = meerkat_mob::MobDefinition::from_toml(
            "[mob]\nid = \"test_mob_spawn_helper\"\n\n[profiles.worker]\nmodel = \"claude-sonnet-4-6\"\n\n[profiles.worker.tools]\nbuiltins = true\ncomms = true\n",
        )
        .expect("minimal mob definition");
        let mob_id = state
            .mob_state
            .mob_create_definition(definition)
            .await
            .expect("create mob");

        let app = router(state);
        let request = axum::http::Request::builder()
            .method("POST")
            .uri(format!("/mob/{mob_id}/spawn-helper"))
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({
                    "prompt": "Hello from helper",
                    "agent_identity": "helper-rest",
                    "role_name": "worker",
                    "result_label": "rest-helper-result",
                    "max_text_bytes": 4096,
                })
                .to_string(),
            ))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            status,
            StatusCode::OK,
            "spawn helper route failed: {}",
            String::from_utf8_lossy(&body)
        );
        let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(payload["agent_identity"], "helper-rest");
        assert_eq!(payload["bounded_result"]["label"], "rest-helper-result");
        assert!(payload["output"].is_string());
        assert!(payload["tokens_used"].is_number());
        assert!(payload["session_id"].is_string());
        assert!(payload["usage"].is_object());
        assert!(payload["turns"].is_number());
        assert!(payload["tool_calls"].is_number());
        assert!(payload.get("retirement_error").is_none());
        assert!(
            payload["member_ref"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            "member_ref must be populated"
        );
        assert!(
            payload.get("agent_runtime_id").is_none(),
            "binding-era agent_runtime_id must not leak to app-facing responses"
        );
    }

    /// #115: the REST surface must not mint mob-member identity. A
    /// spawn-helper request without `agent_identity` fails closed with 400
    /// instead of fabricating a synthetic `helper-{uuid}`.
    #[cfg(feature = "mob")]
    #[tokio::test]
    async fn test_mob_spawn_helper_without_agent_identity_fails_closed() {
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        let temp = TempDir::new().unwrap();
        let state = AppState::load_from(temp.path().to_path_buf())
            .await
            .unwrap();

        let app = router(state);
        let request = axum::http::Request::builder()
            .method("POST")
            .uri("/mob/some-mob/spawn-helper")
            .header("content-type", "application/json")
            .body(Body::from(
                serde_json::json!({
                    "prompt": "Hello from helper",
                    "result_label": "missing-identity",
                    "max_text_bytes": 4096,
                })
                .to_string(),
            ))
            .unwrap();
        let response = app.oneshot(request).await.unwrap();
        let status = response.status();
        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "missing agent_identity must be a 400, got: {}",
            String::from_utf8_lossy(&body)
        );
        assert!(
            String::from_utf8_lossy(&body).contains("agent_identity"),
            "error must name the missing field"
        );
    }

    // -----------------------------------------------------------------------
    // Live MCP tests
    // -----------------------------------------------------------------------

    #[cfg(feature = "mcp")]
    mod mcp_tests {
        use super::*;
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        async fn make_test_state() -> (AppState, TempDir) {
            let temp = TempDir::new().unwrap();
            let state = AppState::load_from(temp.path().to_path_buf())
                .await
                .unwrap();
            (state, temp)
        }

        /// A REST session's live router launches local stdio servers inside
        /// the host's MCP stdio launch profile, as a factory-built router
        /// does. Under a required profile the backend refuses
        /// (`require_descendant_termination` is unsupported on every
        /// backend), so the server is refused typed and never starts.
        #[cfg(unix)]
        #[tokio::test]
        async fn live_mcp_router_launches_inside_the_host_stdio_launch_profile() {
            use meerkat_core::confinement::{
                ConfinementRefusal, ConfinementSpec, FilesystemAccess, IpNetworkAccess, PathAccess,
                PlatformBaseline,
            };

            let (mut state, temp) = make_test_state().await;
            let root = temp.path().canonicalize().unwrap();
            let marker = root.join("rest-live-add-launch-marker");
            let requirement = ConfinementSpec {
                baseline: PlatformBaseline::CommandRuntimeV1,
                read: FilesystemAccess::Paths(vec![PathAccess::Subtree(root.clone())]),
                write: FilesystemAccess::Paths(vec![PathAccess::Subtree(root.clone())]),
                deny_read: vec![],
                deny_write: vec![],
                network: IpNetworkAccess::Denied,
                unix_connect: vec![],
                require_descendant_termination: true,
            }
            .try_into()
            .unwrap();
            state.mcp_stdio_launch_profile =
                meerkat::McpStdioLaunchProfile::required(requirement, root.clone());

            let adapter = McpRouterAdapter::new(session_mcp_router(&state, &SessionId::new()));
            // Session build binds the session's surface handle the same way.
            meerkat_core::AgentToolDispatcher::bind_external_tool_surface_handle(
                &adapter,
                Arc::new(meerkat_runtime::handles::RuntimeExternalToolSurfaceHandle::ephemeral()),
            );
            adapter
                .stage_add(meerkat_core::McpServerConfig::stdio(
                    "confined-live-add",
                    "/bin/sh",
                    vec!["-c".into(), "printf entered > \"$MARKER\"".into()],
                    std::collections::HashMap::from([(
                        "MARKER".into(),
                        marker.display().to_string(),
                    )]),
                ))
                .await
                .unwrap();
            adapter.apply_staged().await.unwrap();
            let deltas = adapter
                .wait_until_ready(std::time::Duration::from_secs(15))
                .await
                .unwrap();

            assert!(
                deltas.iter().any(|delta| {
                    delta.target == "confined-live-add"
                        && delta.phase == meerkat_core::ExternalToolDeltaPhase::Failed
                        && delta.confinement_refusal
                            == Some(ConfinementRefusal::UnsupportedRequirement)
                }),
                "the live add is refused by the host's launch boundary: {deltas:?}"
            );
            assert!(
                !marker.exists(),
                "a refused live add never starts the server process"
            );
            adapter.shutdown().await;
        }

        /// A REST state loaded with the host's attempt guards begins them
        /// before each stdio attempt of a session's live router, for that
        /// session: a refusing host refuses the add, and its process never
        /// starts.
        #[cfg(unix)]
        #[tokio::test]
        async fn live_mcp_router_begins_the_host_attempt_guard() {
            #[derive(Default)]
            struct Refusing(std::sync::Mutex<Vec<meerkat::McpAttemptGuardRequest>>);
            #[async_trait::async_trait]
            impl meerkat::McpAttemptGuardFactory for Refusing {
                async fn begin(
                    &self,
                    request: meerkat::McpAttemptGuardRequest,
                    _cancel: meerkat::McpAttemptCancellation,
                ) -> Result<
                    Option<Box<dyn meerkat::McpAttemptGuard>>,
                    meerkat_core::mcp_attachment::McpAttachmentRefusal,
                > {
                    self.0.lock().unwrap().push(request);
                    Err(meerkat_core::mcp_attachment::McpAttachmentRefusal::Denied)
                }
            }

            let refusing = Arc::new(Refusing::default());
            let guards = meerkat::McpAttemptGuards::new(
                Arc::clone(&refusing) as Arc<dyn meerkat::McpAttemptGuardFactory>,
                meerkat::McpAttemptGuardBounds::DEFAULT,
            );
            let temp = TempDir::new().unwrap();
            let state =
                AppState::load_from_with_attempt_guards(temp.path().to_path_buf(), guards.clone())
                    .await
                    .unwrap();
            // The loader installs the guards on the state's own factory, so
            // the routers that factory builds (on a governed runtime) are
            // guarded too.
            assert!(state.session_service.mcp_attempt_guards().is_some());
            let marker = temp.path().join("rest-guarded-live-add-marker");
            let session_id = SessionId::new();
            let adapter = McpRouterAdapter::new(session_mcp_router(&state, &session_id));
            meerkat_core::AgentToolDispatcher::bind_external_tool_surface_handle(
                &adapter,
                Arc::new(meerkat_runtime::handles::RuntimeExternalToolSurfaceHandle::ephemeral()),
            );
            adapter
                .stage_add(meerkat_core::McpServerConfig::stdio(
                    "guarded-live-add",
                    "/bin/sh",
                    vec!["-c".into(), "printf entered > \"$MARKER\"".into()],
                    std::collections::HashMap::from([(
                        "MARKER".into(),
                        marker.display().to_string(),
                    )]),
                ))
                .await
                .unwrap();
            adapter.apply_staged().await.unwrap();
            let deltas = adapter
                .wait_until_ready(std::time::Duration::from_secs(15))
                .await
                .unwrap();
            assert!(
                deltas.iter().any(|delta| {
                    delta.target == "guarded-live-add"
                        && delta.phase == meerkat_core::ExternalToolDeltaPhase::Failed
                }),
                "the host's guard refuses the live add: {deltas:?}"
            );
            assert!(
                !marker.exists(),
                "a refused live add never starts the server process"
            );
            let requests = refusing.0.lock().unwrap().clone();
            assert_eq!(requests.len(), 1, "the guard began once: {requests:?}");
            assert_eq!(requests[0].key.server, "guarded-live-add");
            assert_eq!(requests[0].key.construction, adapter.construction_id());
            assert_eq!(requests[0].owner.session_id, session_id);
            adapter.shutdown().await;
            let _ = guards
                .close_and_join(tokio::time::Instant::now() + std::time::Duration::from_secs(10))
                .await;
        }

        #[tokio::test]
        async fn test_mcp_nonexistent_session_404() {
            let (state, _temp) = make_test_state().await;
            let fake_id = SessionId::new();
            let app = router(state);
            let body = serde_json::json!({
                "session_id": fake_id.to_string(),
                "server_config": {"name": "test-server", "command": "echo", "args": ["hello"]}
            });
            let request = axum::http::Request::builder()
                .method("POST")
                .uri(format!("/sessions/{fake_id}/mcp/add"))
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_string(&body).unwrap()))
                .unwrap();
            let response = app.oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
        }

        #[tokio::test]
        async fn rest_session_mcp_router_gets_interactive_auth_by_default() {
            use axum::response::IntoResponse;
            let (state, _temp) = make_test_state().await;
            // A standalone OAuth-demanding MCP endpoint, not a REST route
            // (the path is not a literal so the surface scanner skips it).
            let endpoint_path = "/mcp";
            let app = Router::new().route(
                endpoint_path,
                post(|| async {
                    (
                        StatusCode::UNAUTHORIZED,
                        [(
                            "www-authenticate",
                            r#"Bearer resource_metadata="/.well-known/oauth-protected-resource/mcp""#,
                        )],
                    )
                        .into_response()
                }),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}/mcp", listener.local_addr().unwrap());
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

            let mut config = meerkat_core::mcp_config::McpServerConfig::streamable_http(
                "guarded",
                url,
                std::collections::HashMap::new(),
            );
            if let meerkat_core::mcp_config::McpTransportConfig::Http(http) = &mut config.transport
            {
                http.oauth_account = Some("subject-7".to_owned());
            }
            // The session router's resolver serves the state's realm, so the
            // awaiting target, and the one the login-completion hook gets, is
            // realm-scoped.
            let target =
                meerkat::McpServerIdentity::from_config_in_realm(state.realm.clone(), &config)
                    .unwrap();
            let adapter = McpRouterAdapter::new(session_mcp_router(&state, &SessionId::new()));
            // Session build binds the session's surface handle the same way.
            meerkat_core::AgentToolDispatcher::bind_external_tool_surface_handle(
                &adapter,
                Arc::new(meerkat_runtime::handles::RuntimeExternalToolSurfaceHandle::ephemeral()),
            );
            adapter.stage_add(config).await.unwrap();
            adapter.apply_staged().await.unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                adapter.poll_lifecycle_actions().await.unwrap();
                let awaiting = adapter.servers_awaiting_authorization().await;
                if !awaiting.is_empty() {
                    assert_eq!(awaiting, vec![target.clone()]);
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "OAuth-protected live server never reported awaiting authorization"
                );
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }

            // The REST login-completion hook stages the exact awaiting server
            // in this server's sessions, once.
            let (lifecycle_tx, lifecycle_rx) = mpsc::unbounded_channel();
            let session_id = SessionId::new();
            state.mcp_sessions.write().await.insert(
                session_id.clone(),
                SessionMcpState {
                    adapter: Arc::new(adapter),
                    turn_counter: 0,
                    lifecycle_tx,
                    lifecycle_rx,
                    drain_task_running: Arc::new(AtomicBool::new(false)),
                },
            );
            let landed = crate::mcp_credential_landed(&state, &target).await;
            assert_eq!(landed.len(), 1);
            assert_eq!(landed[0].0, session_id);
            assert!(matches!(landed[0].1, Ok(meerkat::AuthorizedRetry::Staged)));
            let again = crate::mcp_credential_landed(&state, &target).await;
            assert!(matches!(
                again[0].1,
                Ok(meerkat::AuthorizedRetry::AlreadyPending)
            ));
        }

        #[tokio::test]
        async fn test_mcp_add_empty_server_name_400() {
            let (state, _temp) = make_test_state().await;
            // Create a session first (even though it won't run an LLM call,
            // the MCP adapter is attached at creation time).
            let session_id = SessionId::new();
            {
                let mut map = state.mcp_sessions.write().await;
                let adapter = Arc::new(McpRouterAdapter::new(McpRouter::new_with_stdio_profile(
                    meerkat_mcp::McpStdioLaunchProfile::trusted_host(),
                )));
                let (tx, rx) = mpsc::unbounded_channel();
                map.insert(
                    session_id.clone(),
                    SessionMcpState {
                        adapter,
                        turn_counter: 0,
                        lifecycle_tx: tx,
                        lifecycle_rx: rx,
                        drain_task_running: Arc::new(AtomicBool::new(false)),
                    },
                );
            }

            let app = router(state);
            let body = serde_json::json!({
                "session_id": session_id.to_string(),
                "server_config": {"name": "  ", "command": "echo"}
            });
            let request = axum::http::Request::builder()
                .method("POST")
                .uri(format!("/sessions/{session_id}/mcp/add"))
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_string(&body).unwrap()))
                .unwrap();
            let response = app.oneshot(request).await.unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let body_bytes = response.into_body().collect().await.unwrap().to_bytes();
            let error: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
            assert!(
                error["error"]
                    .as_str()
                    .unwrap()
                    .contains("server_name cannot be empty")
            );
        }

        #[tokio::test]
        async fn test_mcp_routes_registered() {
            // With mcp feature enabled, the routes should exist.
            let (state, _temp) = make_test_state().await;
            let fake_id = SessionId::new();
            let app = router(state);

            // POST to /sessions/X/mcp/add — route exists (will get 404 for missing session).
            let body = serde_json::json!({
                "session_id": fake_id.to_string(),
                "server_config": {"name": "srv", "command": "echo"}
            });
            let request = axum::http::Request::builder()
                .method("POST")
                .uri(format!("/sessions/{fake_id}/mcp/add"))
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_string(&body).unwrap()))
                .unwrap();
            let response = app.oneshot(request).await.unwrap();
            // 404 NOT_FOUND (session not found), not 405 (route not found).
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            let body_bytes = response.into_body().collect().await.unwrap().to_bytes();
            let error: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
            assert_eq!(error["code"].as_str().unwrap(), "NOT_FOUND");
        }

        #[tokio::test]
        async fn test_mcp_response_shape() {
            // Verify the response builder produces correct shape.
            let resp = meerkat::surface::mcp_live_response(
                "sid_123".to_string(),
                meerkat_contracts::McpLiveOperation::Add,
                Some("test-server".to_string()),
                false,
            );
            assert_eq!(resp.session_id, "sid_123");
            assert_eq!(resp.operation, meerkat_contracts::McpLiveOperation::Add);
            assert_eq!(resp.server_name, Some("test-server".to_string()));
            assert_eq!(resp.status, meerkat_contracts::McpLiveOpStatus::Staged);
            assert!(!resp.persisted);
            assert!(resp.applied_at_turn.is_none());
        }

        #[test]
        fn test_mcp_response_shape_tracks_persisted_flag() {
            let resp = meerkat::surface::mcp_live_response(
                "sid_123".to_string(),
                meerkat_contracts::McpLiveOperation::Add,
                Some("test-server".to_string()),
                true,
            );
            assert!(resp.persisted);
        }

        #[test]
        fn test_conflict_error_is_409() {
            let err = ApiError::Conflict("test conflict".to_string());
            let response = err.into_response();
            assert_eq!(response.status(), StatusCode::CONFLICT);
        }

        #[tokio::test]
        async fn test_duplicate_input_error_returns_409_with_existing_id() {
            let err = ApiError::DuplicateInput {
                existing_id: "input-abc-123".to_string(),
            };
            let response = err.into_response();
            assert_eq!(response.status(), StatusCode::CONFLICT);
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(json["error"], "duplicate_input");
            assert_eq!(json["code"], "DUPLICATE_INPUT");
            assert_eq!(json["existing_id"], "input-abc-123");
        }
    }

    mod request_cancel_tests {
        use super::*;
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        #[tokio::test]
        async fn test_missing_header_works_normally() {
            let temp = TempDir::new().unwrap();
            let mut state = AppState::load_from(temp.path().to_path_buf())
                .await
                .unwrap();
            state.llm_client_override = Some(Arc::new(MockLlmClient));
            let app = router(state);

            let response = tokio::time::timeout(
                std::time::Duration::from_secs(10),
                app.oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/sessions")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            serde_json::json!({"prompt": "Hello"}).to_string(),
                        ))
                        .unwrap(),
                ),
            )
            .await
            .expect("should not timeout")
            .unwrap();

            assert_eq!(response.status(), StatusCode::OK);
        }

        #[tokio::test]
        async fn test_empty_request_id_returns_400() {
            let temp = TempDir::new().unwrap();
            let mut state = AppState::load_from(temp.path().to_path_buf())
                .await
                .unwrap();
            state.llm_client_override = Some(Arc::new(MockLlmClient));
            let app = router(state);

            let response = app
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/sessions")
                        .header("content-type", "application/json")
                        .header("x-meerkat-request-id", "")
                        .body(Body::from(
                            serde_json::json!({"prompt": "Hello"}).to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert!(
                payload["error"]
                    .as_str()
                    .unwrap()
                    .contains("must not be empty")
            );
        }

        #[tokio::test]
        async fn test_cancel_unknown_returns_404() {
            let temp = TempDir::new().unwrap();
            let state = AppState::load_from(temp.path().to_path_buf())
                .await
                .unwrap();
            let app = router(state);

            let response = app
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/requests/nonexistent-req/cancel")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::NOT_FOUND);
        }

        #[tokio::test]
        async fn test_interrupt_unknown_session_returns_404() {
            use axum::body::Body;
            use tower::ServiceExt;

            let temp = TempDir::new().unwrap();
            let state = AppState::load_from(temp.path().to_path_buf())
                .await
                .unwrap();
            let app = router(state);
            let unknown_session_id = SessionId::new();

            let response = app
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(format!("/sessions/{unknown_session_id}/interrupt"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();

            assert_eq!(response.status(), StatusCode::NOT_FOUND);
        }

        #[tokio::test]
        async fn test_interrupt_service_owned_idle_session_returns_ok() {
            use axum::body::Body;
            use http_body_util::BodyExt;
            use tower::ServiceExt;

            let temp = TempDir::new().unwrap();
            let mut state = AppState::load_from(temp.path().to_path_buf())
                .await
                .unwrap();
            state.llm_client_override = Some(Arc::new(MockLlmClient));
            let pre_session = Session::new();
            let bindings = state
                .runtime_adapter
                .prepare_bindings(pre_session.id().clone())
                .await
                .expect("runtime bindings should prepare");
            let created = state
                .session_service
                .create_session(SvcCreateSessionRequest {
                    injected_context: Vec::new(),
                    model: resolved_default_model(&state).await,
                    prompt: "Hello".to_string().into(),
                    system_prompt: meerkat::SystemPromptOverride::Inherit,
                    max_tokens: Some(state.max_tokens),
                    event_tx: None,
                    initial_turn: InitialTurnPolicy::Defer,
                    deferred_prompt_policy: DeferredPromptPolicy::Discard,
                    build: Some(SessionBuildOptions {
                        custom_models: std::collections::BTreeMap::new(),
                        image_generation_provider: None,
                        auto_compact_threshold_override: None,
                        compaction_curator_override: None,
                        resume_session: Some(pre_session),
                        llm_client_override: state
                            .llm_client_override
                            .clone()
                            .map(encode_llm_client_override_for_service),
                        runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                        ..Default::default()
                    }),
                    labels: None,
                })
                .await
                .expect("service-owned idle session should be created");
            let app = router(state);

            let response = app
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(format!("/sessions/{}/interrupt", created.session_id))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();

            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(
                status,
                StatusCode::OK,
                "interrupt response body: {}",
                String::from_utf8_lossy(&body)
            );
            let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(payload["interrupted"], true);
        }

        /// `POST /sessions/{id}/runs/{run_id}/stop`: a stale run id on a
        /// live session is the typed `not_current` receipt, a malformed run id
        /// is 400, and an unknown session is 404.
        #[tokio::test]
        async fn test_stop_session_run_reports_not_current_and_rejects_bad_targets() {
            use axum::body::Body;
            use http_body_util::BodyExt;
            use tower::ServiceExt;

            let temp = TempDir::new().unwrap();
            let mut state = AppState::load_from(temp.path().to_path_buf())
                .await
                .unwrap();
            state.llm_client_override = Some(Arc::new(MockLlmClient));
            let pre_session = Session::new();
            let bindings = state
                .runtime_adapter
                .prepare_bindings(pre_session.id().clone())
                .await
                .expect("runtime bindings should prepare");
            let created = state
                .session_service
                .create_session(SvcCreateSessionRequest {
                    injected_context: Vec::new(),
                    model: resolved_default_model(&state).await,
                    prompt: "Hello".to_string().into(),
                    system_prompt: meerkat::SystemPromptOverride::Inherit,
                    max_tokens: Some(state.max_tokens),
                    event_tx: None,
                    initial_turn: InitialTurnPolicy::Defer,
                    deferred_prompt_policy: DeferredPromptPolicy::Discard,
                    build: Some(SessionBuildOptions {
                        custom_models: std::collections::BTreeMap::new(),
                        image_generation_provider: None,
                        auto_compact_threshold_override: None,
                        compaction_curator_override: None,
                        resume_session: Some(pre_session),
                        llm_client_override: state
                            .llm_client_override
                            .clone()
                            .map(encode_llm_client_override_for_service),
                        runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                        ..Default::default()
                    }),
                    labels: None,
                })
                .await
                .expect("idle session should be created");
            let app = router(state);
            let stale = meerkat_core::lifecycle::RunId::new().to_string();
            let post = |uri: String| {
                axum::http::Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"reason":"stop"}"#))
                    .unwrap()
            };

            let response = app
                .clone()
                .oneshot(post(format!(
                    "/sessions/{}/runs/{stale}/stop",
                    created.session_id
                )))
                .await
                .unwrap();
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
            let payload: meerkat_contracts::StopRunResult =
                serde_json::from_slice(&body).expect("typed StopRunResult");
            assert_eq!(payload.session_id, created.session_id.to_string());
            assert_eq!(
                payload.receipt,
                meerkat_contracts::WireRunStopReceipt::NotCurrent {
                    run_id: stale.clone(),
                    current_run_id: None,
                }
            );

            let response = app
                .clone()
                .oneshot(post(format!(
                    "/sessions/{}/runs/not-a-uuid/stop",
                    created.session_id
                )))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);

            let response = app
                .oneshot(post(format!(
                    "/sessions/{}/runs/{stale}/stop",
                    meerkat_core::SessionId::new()
                )))
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
        }

        #[tokio::test]
        async fn test_interrupt_cold_persisted_stopped_projection_is_noop_when_session_exists() {
            use axum::body::Body;
            use http_body_util::BodyExt;
            use tower::ServiceExt;

            let temp = TempDir::new().unwrap();
            let mut state = AppState::load_from(temp.path().to_path_buf())
                .await
                .unwrap();
            state.llm_client_override = Some(Arc::new(MockLlmClient));
            let pre_session = Session::new();
            let bindings = state
                .runtime_adapter
                .prepare_bindings(pre_session.id().clone())
                .await
                .expect("runtime bindings should prepare");
            let created = state
                .session_service
                .create_session(SvcCreateSessionRequest {
                    injected_context: Vec::new(),
                    model: resolved_default_model(&state).await,
                    prompt: "Hello".to_string().into(),
                    system_prompt: meerkat::SystemPromptOverride::Inherit,
                    max_tokens: Some(state.max_tokens),
                    event_tx: None,
                    initial_turn: InitialTurnPolicy::Defer,
                    deferred_prompt_policy: DeferredPromptPolicy::Discard,
                    build: Some(SessionBuildOptions {
                        custom_models: std::collections::BTreeMap::new(),
                        image_generation_provider: None,
                        auto_compact_threshold_override: None,
                        compaction_curator_override: None,
                        resume_session: Some(pre_session),
                        llm_client_override: state
                            .llm_client_override
                            .clone()
                            .map(encode_llm_client_override_for_service),
                        runtime_build_mode: meerkat_core::RuntimeBuildMode::SessionOwned(bindings),
                        ..Default::default()
                    }),
                    labels: None,
                })
                .await
                .expect("service-owned idle session should be created");
            state
                .runtime_adapter
                .register_session(created.session_id.clone())
                .await
                .expect("register session");
            state
                .runtime_adapter
                .stop_runtime_executor(&created.session_id, "seed stopped projection")
                .await
                .expect("runtime state should persist");
            assert_eq!(
                state
                    .session_service
                    .persisted_runtime_state(&created.session_id)
                    .await
                    .expect("runtime-state projection load should succeed"),
                Some(meerkat_runtime::RuntimeState::Stopped)
            );

            // Replace process-local machine authority while preserving the
            // durable stores. Graceful unregister would finalize Stopped to
            // Idle and make this cold-restart regression test vacuous.
            state.runtime_adapter = Arc::new(
                meerkat_runtime::MeerkatMachine::persistent(
                    state.session_service.runtime_store(),
                    state.session_service.blob_store(),
                )
                .expect("construct runtime authority"),
            );
            assert!(
                !state
                    .runtime_adapter
                    .contains_session(&created.session_id)
                    .await,
                "cold REST runtime must not inherit process-local registration"
            );
            let app = router(state);

            let response = app
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri(format!("/sessions/{}/interrupt", created.session_id))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();

            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(status, StatusCode::OK);
            let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(payload["interrupted"], true);
        }

        #[tokio::test]
        async fn test_publish_terminal_after_cancel_returns_request_cancelled() {
            let executor = SurfaceRequestExecutor::new(std::time::Duration::from_millis(1));
            let ctx = executor.begin_request("rest-cancel-before-publish", noop_request_action());

            assert_eq!(
                executor.cancel_request(ctx.key()).await,
                meerkat::surface::CancelOutcome::Cancelled
            );

            let result = with_request_lifecycle(
                &executor,
                Some(ctx),
                RequestTerminal::Publish(Err(ApiError::Internal(
                    "publish response must not leak after cancel".to_string(),
                ))),
            )
            .await;

            assert!(matches!(
                result,
                Err(ApiError::RequestCancelled { details: None })
            ));
            assert_eq!(executor.phase("rest-cancel-before-publish"), None);
        }

        #[tokio::test]
        async fn test_unpublished_success_after_cancel_returns_request_cancelled() {
            let executor = SurfaceRequestExecutor::new(std::time::Duration::from_millis(1));
            let ctx = executor.begin_request("rest-cancel-before-success", noop_request_action());
            let realm = meerkat_core::RealmId::parse("rest-cancel").unwrap();
            let response = run_result_to_response(
                meerkat_core::types::RunResult {
                    reasoning_effort: None,
                    text: "must not leak".to_string(),
                    session_id: SessionId::new(),
                    usage: meerkat_core::types::Usage::default(),
                    turns: 1,
                    tool_calls: 0,
                    terminal_cause_kind: None,
                    structured_output: None,
                    extraction_error: None,
                    schema_warnings: None,
                    skill_diagnostics: None,
                    run_usage: None,
                    request_usage: Vec::new(),
                },
                &realm,
            );

            assert_eq!(
                executor.cancel_request(ctx.key()).await,
                meerkat::surface::CancelOutcome::Cancelled
            );

            let result = with_request_lifecycle(
                &executor,
                Some(ctx),
                RequestTerminal::RespondWithoutPublish(Ok(Json(response))),
            )
            .await;

            assert!(matches!(
                result,
                Err(ApiError::RequestCancelled { details: None })
            ));
            assert_eq!(executor.phase("rest-cancel-before-success"), None);
        }

        #[tokio::test]
        async fn test_missing_runtime_terminal_evidence_fails_closed() {
            let temp = TempDir::new().unwrap();
            let state = load_rest_state_with_capacity(&temp, 1).await;
            let session_id = SessionId::new();
            let input_id = meerkat_core::lifecycle::InputId::new();
            let existing_id = meerkat_core::lifecycle::InputId::new();
            let realm = meerkat_core::RealmId::parse("rest-missing-terminal").unwrap();
            let outcome = meerkat_runtime::AcceptOutcome::Deduplicated {
                input_id,
                existing_id,
                existing_seed: meerkat_runtime::input_state::InputStateSeed::new_accepted(),
            };

            let result = completion_handle_to_api_result(
                "continue",
                &state,
                &outcome,
                None,
                &session_id,
                &realm,
                false,
            )
            .await;

            match result {
                Err(ApiError::InternalWithData {
                    message,
                    code,
                    details,
                }) => {
                    assert_eq!(code, "MISSING_RUNTIME_TERMINAL_EVIDENCE");
                    assert!(
                        message.contains("without completion terminal evidence"),
                        "unexpected message: {message}"
                    );
                    assert_eq!(details["authority"], "runtime/session");
                    assert_eq!(details["session_created"], false);
                }
                other => panic!("expected typed missing terminal evidence error, got {other:?}"),
            }
        }

        #[derive(Clone)]
        struct RequestLifecycleProbeState {
            executor: SurfaceRequestExecutor,
        }

        async fn publish_after_cancel_probe(
            State(state): State<RequestLifecycleProbeState>,
            headers: axum::http::HeaderMap,
        ) -> Result<Json<SessionResponse>, ApiError> {
            let ctx = extract_request_context(&headers, &state.executor)?;
            if let Some(ctx) = ctx.as_ref() {
                let _ = state.executor.cancel_request(ctx.key()).await;
            }
            with_request_lifecycle(
                &state.executor,
                ctx,
                RequestTerminal::Publish(Err(ApiError::Internal(
                    "publish response must not cross HTTP after cancel".to_string(),
                ))),
            )
            .await
        }

        #[tokio::test]
        async fn test_publish_terminal_after_cancel_returns_http_499() {
            let app = Router::new()
                .route("/probe", post(publish_after_cancel_probe))
                .with_state(RequestLifecycleProbeState {
                    executor: SurfaceRequestExecutor::new(std::time::Duration::from_millis(1)),
                });

            let response = app
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/probe")
                        .header("x-meerkat-request-id", "rest-http-cancel-before-publish")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();

            assert_eq!(
                response.status(),
                StatusCode::from_u16(499).expect("499 should be a valid status")
            );
            let body = response.into_body().collect().await.unwrap().to_bytes();
            let payload: serde_json::Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(payload["code"], "REQUEST_CANCELLED");
        }
    }

    /// Verify MCP routes are NOT registered when the feature is off.
    #[cfg(not(feature = "mcp"))]
    mod mcp_feature_off_tests {
        use super::*;
        use axum::body::Body;
        use tower::ServiceExt;

        #[tokio::test]
        async fn test_mcp_routes_not_registered_without_feature() {
            let temp = TempDir::new().unwrap();
            let state = AppState::load_from(temp.path().to_path_buf())
                .await
                .unwrap();
            let app = router(state);

            let body = serde_json::json!({
                "session_id": "fake",
                "server_config": {"name": "srv", "command": "echo"}
            });
            let request = axum::http::Request::builder()
                .method("POST")
                .uri("/sessions/fake/mcp/add")
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_string(&body).unwrap()))
                .unwrap();
            let response = app.oneshot(request).await.unwrap();
            // Should be 405 Method Not Allowed (route doesn't exist for POST).
            assert_ne!(response.status(), StatusCode::OK);
        }
    }

    /// Verify config-read endpoints propagate a typed `ConfigError` instead of
    /// laundering it into `Config::default()` and returning a 200 with phantom
    /// content.
    mod config_fault_propagation_tests {
        use super::*;
        use axum::body::Body;
        use http_body_util::BodyExt;
        use tower::ServiceExt;

        /// Config store whose `get()` always returns a typed fault.
        struct FailingConfigStore;

        #[async_trait]
        impl ConfigStore for FailingConfigStore {
            async fn get(&self) -> Result<Config, meerkat_core::ConfigError> {
                Err(meerkat_core::ConfigError::Validation("boom".to_string()))
            }

            async fn set(&self, _config: Config) -> Result<(), meerkat_core::ConfigError> {
                Err(meerkat_core::ConfigError::Validation("boom".to_string()))
            }

            async fn patch(
                &self,
                _delta: ConfigDelta,
            ) -> Result<Config, meerkat_core::ConfigError> {
                Err(meerkat_core::ConfigError::Validation("boom".to_string()))
            }

            async fn set_held(
                &self,
                _guard: &meerkat_core::AdmissionGuard,
                _config: Config,
            ) -> Result<(), meerkat_core::ConfigError> {
                Err(meerkat_core::ConfigError::Validation("boom".to_string()))
            }

            async fn patch_held(
                &self,
                _guard: &meerkat_core::AdmissionGuard,
                _delta: ConfigDelta,
            ) -> Result<Config, meerkat_core::ConfigError> {
                Err(meerkat_core::ConfigError::Validation("boom".to_string()))
            }
        }

        async fn assert_config_fault_endpoint(uri: &str) {
            let temp = TempDir::new().unwrap();
            let mut state = AppState::load_from(temp.path().to_path_buf())
                .await
                .unwrap();
            state.config_store = Arc::new(FailingConfigStore);
            let app = router(state);

            let request = axum::http::Request::builder()
                .method("GET")
                .uri(uri)
                .body(Body::empty())
                .unwrap();
            let response = app.oneshot(request).await.unwrap();
            let status = response.status();
            let body = response.into_body().collect().await.unwrap().to_bytes();
            assert_eq!(
                status,
                StatusCode::INTERNAL_SERVER_ERROR,
                "{uri} must return 500 on a config fault, got body: {}",
                String::from_utf8_lossy(&body)
            );
            let payload: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(
                payload["code"], "CONFIGURATION_ERROR",
                "{uri} must surface CONFIGURATION_ERROR on a config fault: {payload}"
            );
        }

        #[tokio::test]
        async fn capabilities_endpoint_propagates_config_fault() {
            assert_config_fault_endpoint("/capabilities").await;
        }

        #[tokio::test]
        async fn models_catalog_endpoint_propagates_config_fault() {
            assert_config_fault_endpoint("/models/catalog").await;
        }
    }

    /// rkat-rest never hosts a stock-governed realm's schedules: it opens its
    /// realm only through the ordinary open, so its startup refuses a governed
    /// realm with `PersistenceError::RealmGoverned`. The control starts an
    /// ungoverned realm through the same constructor.
    #[tokio::test]
    async fn rest_startup_refuses_a_governed_realm() {
        let temp = TempDir::new().unwrap();
        let realms_root = temp.path().join("realms");
        let bootstrap = |realm_id: &str| {
            let mut bootstrap = RuntimeBootstrap::default();
            bootstrap.realm.selection = RealmSelection::Explicit {
                realm_id: realm_id.to_string(),
            };
            bootstrap.realm.backend_hint = Some("sqlite".to_string());
            bootstrap.realm.state_root = Some(realms_root.clone());
            bootstrap.context.context_root = Some(temp.path().to_path_buf());
            bootstrap.context.user_config_root = Some(temp.path().join("user"));
            bootstrap
        };
        meerkat_store::ensure_realm_manifest_in(
            &realms_root,
            "governed-rest",
            Some(meerkat_store::RealmBackend::Sqlite),
            None,
        )
        .await
        .expect("materialize the realm");
        meerkat_store::govern_realm_in(&realms_root, "governed-rest")
            .await
            .expect("govern the realm");

        let control = AppState::load_from_with_bootstrap_and_confinement(
            temp.path().to_path_buf(),
            bootstrap("ordinary-rest"),
            false,
            test_credential_store(temp.path()),
            None,
        )
        .await;
        assert!(
            control.is_ok(),
            "an ungoverned realm starts: {:?}",
            control.err().map(|error| error.to_string())
        );

        let refused = AppState::load_from_with_bootstrap_and_confinement(
            temp.path().to_path_buf(),
            bootstrap("governed-rest"),
            false,
            test_credential_store(temp.path()),
            None,
        )
        .await
        .err()
        .expect("a governed realm is refused at startup");
        assert!(
            matches!(
                refused.downcast_ref::<meerkat::PersistenceError>(),
                Some(meerkat::PersistenceError::RealmGoverned { .. })
            ),
            "{refused}"
        );
    }

    /// One `apply_patch` add of `path` through a builtin dispatcher of
    /// `factory`: whether the tool wrote the file.
    async fn file_tool_writes(factory: &AgentFactory, path: &str) -> bool {
        let dispatcher = factory
            .build_builtin_dispatcher(
                Arc::new(meerkat::MemoryTaskStore::new()),
                meerkat::BuiltinToolConfig::default(),
                None,
                None,
                None,
                None,
                None,
            )
            .await
            .expect("a builtin dispatcher builds");
        let args = json!({
            "patch": format!("*** Begin Patch\n*** Add File: {path}\n+written by the model\n*** End Patch")
        });
        let raw = serde_json::value::RawValue::from_string(args.to_string()).expect("raw args");
        let result = dispatcher
            .dispatch(meerkat_core::ToolCallView {
                id: "file-tool",
                name: "apply_patch",
                args: &raw,
            })
            .await;
        match result {
            Ok(_) => true,
            Err(meerkat_core::ToolError::InvalidArguments { reason, .. })
                if reason.contains("engine's own directory") =>
            {
                false
            }
            Err(other) => panic!("{path}: unexpected tool error {other:?}"),
        }
    }

    /// The server's own construction declares its inputs to its agents'
    /// in-process file tools: the factory it builds its sessions with
    /// refuses the realm state root and the realm's documents under it, the
    /// user config document, and the hooks and skills it reads from its
    /// tool root (the instance root when no context root is given), also
    /// where the skills directory is a link to a directory beside it. An
    /// ordinary file under the instance root is still written.
    #[cfg(unix)]
    #[tokio::test]
    async fn rest_file_tools_never_write_the_servers_own_inputs() {
        let temp = TempDir::new().unwrap();
        let instance_root = temp.path().canonicalize().unwrap();
        std::fs::create_dir_all(instance_root.join(".rkat")).unwrap();
        std::fs::create_dir_all(instance_root.join("shared-skills")).unwrap();
        std::os::unix::fs::symlink("../shared-skills", instance_root.join(".rkat/skills")).unwrap();
        let mut bootstrap = RuntimeBootstrap::default();
        bootstrap.realm.state_root = Some(instance_root.join("realms"));
        bootstrap.context.user_config_root = Some(instance_root.join("user"));
        let captured = Arc::new(std::sync::Mutex::new(None));
        let slot = Arc::clone(&captured);
        let state = AppState::load_from_with_bootstrap_confinement_and_factory(
            instance_root.clone(),
            bootstrap,
            false,
            test_credential_store(&instance_root),
            None,
            move |factory| {
                *slot.lock().unwrap() = Some(factory.clone());
                factory
            },
        )
        .await
        .unwrap();
        let factory = captured
            .lock()
            .unwrap()
            .take()
            .expect("the server finished its factory");
        let realm = state.realm.as_str().to_string();

        for path in [
            format!("realms/{realm}/config.toml"),
            format!("realms/{realm}/authorization/grant-owner.jsonl"),
            format!("realms/{realm}/tasks.db"),
            "realms/another-realm/config.toml".to_string(),
            "user/.rkat/config.toml".to_string(),
            ".rkat/config.toml".to_string(),
            "shared-skills/planted/SKILL.md".to_string(),
        ] {
            assert!(
                !file_tool_writes(&factory, &path).await,
                "{path} is the server's own and was written"
            );
            assert!(!instance_root.join(&path).exists(), "{path} exists");
        }
        assert!(
            file_tool_writes(&factory, "workspace/out.txt").await,
            "an ordinary file under the instance root is written"
        );
        assert_eq!(
            std::fs::read_to_string(instance_root.join("workspace/out.txt")).unwrap(),
            "written by the model\n"
        );
    }
}
