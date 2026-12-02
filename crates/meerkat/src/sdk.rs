//! SDK helper functions for tool dispatcher setup.

use std::path::Path;
use std::sync::Arc;
use std::{cmp, collections::HashSet};

#[cfg(feature = "comms")]
use crate::BuildAgentError;
use crate::{AgentFactory, AgentToolDispatcher, Config, HookEngine, HooksConfig};
#[cfg(feature = "comms")]
use crate::{CommsRuntime, CoreCommsConfig};
#[cfg(feature = "comms")]
use meerkat_core::CommsRuntimeMode;
use meerkat_core::ops_lifecycle::OpsLifecycleRegistry;
use meerkat_core::{AgentEvent, format_verbose_event};
use meerkat_hooks::DefaultHookEngine;
use meerkat_tools::builtin::shell::ShellConfig;
use meerkat_tools::{
    BuiltinToolConfig, CompositeDispatcherError, FileTaskStore, MemoryTaskStore, ensure_rkat_dir,
    find_project_root,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// The durable session-scoped comms identity root under an explicit
/// user-global config root: `<user_config_root>/.rkat/session_comms_identity`,
/// where an agent factory whose `user_config_root` is that root keeps each
/// session's key pair. Infallible: it consults no ambient location, unlike
/// [`canonical_session_comms_identity_root`] without a root.
#[cfg(all(feature = "comms", not(target_arch = "wasm32")))]
pub fn session_comms_identity_root_in(user_config_root: &Path) -> std::path::PathBuf {
    user_config_root
        .join(".rkat")
        .join("session_comms_identity")
}

/// Canonical root for durable session-scoped comms identities.
///
/// Public: the `rkat mob host` daemon passes this root into the member-host
/// materialization substrate (multi-host mobs DEC-P3H-3) so a member's
/// per-session keypair is durable across restarts — the same root the
/// factory's own session-scoped comms construction uses (one owner for the
/// identity-root fact).
#[cfg(all(feature = "comms", not(target_arch = "wasm32")))]
pub fn canonical_session_comms_identity_root(
    user_config_root: Option<&Path>,
) -> Result<std::path::PathBuf, String> {
    if let Some(root) = user_config_root {
        return Ok(session_comms_identity_root_in(root));
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").ok_or_else(|| {
            "HOME is not set; cannot resolve session comms identity root".to_string()
        })?;
        #[allow(clippy::needless_return)]
        return Ok(std::path::PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("meerkat")
            .join("session_comms_identity"));
    }

    #[cfg(windows)]
    {
        let local_app_data = std::env::var_os("LOCALAPPDATA").ok_or_else(|| {
            "LOCALAPPDATA is not set; cannot resolve session comms identity root".to_string()
        })?;
        return Ok(std::path::PathBuf::from(local_app_data)
            .join("meerkat")
            .join("session_comms_identity"));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg_state_home) = std::env::var_os("XDG_STATE_HOME") {
            return Ok(std::path::PathBuf::from(xdg_state_home)
                .join("meerkat")
                .join("session_comms_identity"));
        }
        let home = std::env::var_os("HOME").ok_or_else(|| {
            "HOME is not set; cannot resolve session comms identity root".to_string()
        })?;
        Ok(std::path::PathBuf::from(home)
            .join(".local")
            .join("state")
            .join("meerkat")
            .join("session_comms_identity"))
    }

    #[cfg(not(any(target_os = "macos", windows, unix)))]
    {
        Err("session-scoped comms identity root is unsupported on this platform".to_string())
    }
}

/// Typed wrapper for a pre-built session comms runtime riding
/// `SessionBuildOptions.session_comms_runtime_override` (multi-host mobs
/// DEC-P3H-3 — the `llm_client_override` type-erasure precedent).
/// `SessionBuildOptions` lives in `meerkat-core` and cannot name
/// `meerkat_comms::CommsRuntime`, so the override travels as
/// `Arc<dyn Any + Send + Sync>` and is downcast fail-closed at the factory's
/// comms arm.
#[cfg(feature = "comms")]
#[derive(Clone)]
struct ErasedSessionCommsRuntimeOverride(std::sync::Arc<crate::CommsRuntime>);

/// Encode a pre-built session comms runtime for transport in
/// `SessionBuildOptions.session_comms_runtime_override`.
#[cfg(feature = "comms")]
pub fn encode_session_comms_runtime_override_for_service(
    runtime: std::sync::Arc<crate::CommsRuntime>,
) -> std::sync::Arc<dyn std::any::Any + Send + Sync> {
    std::sync::Arc::new(ErasedSessionCommsRuntimeOverride(runtime))
}

/// Decode a session comms runtime override. Accepts exactly the typed
/// wrapper produced by [`encode_session_comms_runtime_override_for_service`];
/// any other payload decodes to `None` — the factory arm treats that as a
/// typed build failure (fail closed), never a silent fallback to config-mode
/// construction.
#[cfg(feature = "comms")]
pub fn decode_session_comms_runtime_override_from_service(
    value: &std::sync::Arc<dyn std::any::Any + Send + Sync>,
) -> Option<std::sync::Arc<crate::CommsRuntime>> {
    value
        .as_ref()
        .downcast_ref::<ErasedSessionCommsRuntimeOverride>()
        .map(|typed| typed.0.clone())
}

/// Resolve layered hooks config (global -> project) without duplicating project entries.
pub async fn resolve_layered_hooks_config(
    context_root: Option<&Path>,
    user_config_root: Option<&Path>,
    active_config: &Config,
) -> HooksConfig {
    resolve_layered_hooks(context_root, user_config_root, active_config)
        .await
        .config
}

/// Layered hooks with the convention file each file entry comes from.
pub(crate) struct LayeredHooks {
    pub(crate) config: HooksConfig,
    /// Each layered entry a convention file states: its id, which file
    /// states it, and whether the user file states the same definition.
    file_entries: Vec<(meerkat_core::HookId, HookFile, bool)>,
    /// The project file as read, when it was.
    project_file: Option<ReadHookSource>,
    /// The user file as read, when it was.
    user_file: Option<ReadHookSource>,
}

/// Which convention file a layered entry comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HookFile {
    Project,
    User,
}

/// A convention file the layering read: its path and the digest of the
/// bytes its hooks were parsed from.
struct ReadHookSource {
    path: std::path::PathBuf,
    sha256: crate::HookSourceDigest,
}

impl ReadHookSource {
    fn as_source(&self) -> crate::HookSource<'_> {
        crate::HookSource::new(&self.path, self.sha256)
    }
}

impl LayeredHooks {
    /// The layered entries whose definition comes from a file `untrusted`
    /// refuses (judged over the bytes the layering read), unless a trusted
    /// user file states the same definition (it is then that file's entry).
    ///
    /// `untrusted` is asked once about each file the layering read and
    /// parsed, however many entries it states and whether or not any of them
    /// survived the layering.
    pub(crate) fn untrusted_entries(
        &self,
        untrusted: impl Fn(crate::HookSource<'_>) -> bool,
    ) -> Vec<meerkat_core::HookId> {
        let user_untrusted = self
            .user_file
            .as_ref()
            .map(|user| untrusted(user.as_source()));
        // Every file the layering read is decided, whether or not one of
        // its entries survived the layering (the build config may shadow
        // them all): the trust's contract is once per read source.
        let project_untrusted = self
            .project_file
            .as_ref()
            .map(|project| untrusted(project.as_source()));
        let user_trusted = user_untrusted == Some(false);
        self.file_entries
            .iter()
            .filter(|(_, file, user_duplicate)| {
                let file_untrusted = match file {
                    HookFile::Project => project_untrusted,
                    HookFile::User => user_untrusted,
                };
                file_untrusted == Some(true) && !(*user_duplicate && user_trusted)
            })
            .map(|(id, _, _)| id.clone())
            .collect()
    }
}

/// [`resolve_layered_hooks_config`], keeping the convention file of each
/// file entry with the digest of the bytes read.
pub(crate) async fn resolve_layered_hooks(
    context_root: Option<&Path>,
    user_config_root: Option<&Path>,
    active_config: &Config,
) -> LayeredHooks {
    let user_cfg_path = user_config_root.map(|root| root.join(".rkat").join("config.toml"));
    let project_cfg_path = context_root.map(|root| root.join(".rkat").join("config.toml"));

    let mut user = None;
    if let Some(user_cfg_path) = user_cfg_path {
        user = read_hooks_config_from(user_cfg_path).await;
    }
    let mut context = None;
    if let Some(project_cfg_path) = project_cfg_path {
        context = read_hooks_config_from(project_cfg_path).await;
    }
    let user_entries = user
        .as_ref()
        .map_or(&[][..], |(cfg, _)| cfg.entries.as_slice());

    let active_hooks = &active_config.hooks;
    let mut layered = HooksConfig {
        default_timeout_ms: active_hooks.default_timeout_ms,
        payload_max_bytes: active_hooks.payload_max_bytes,
        background_max_concurrency: cmp::max(1, active_hooks.background_max_concurrency),
        ..HooksConfig::default()
    };

    // Deterministic precedence: active config > context root > user root.
    let mut file_entries = Vec::new();
    let mut seen_ids: HashSet<_> = HashSet::new();
    for entry in &active_hooks.entries {
        if seen_ids.insert(entry.id.clone()) {
            layered.entries.push(entry.clone());
        }
    }
    if let Some((cfg, _)) = &context {
        for entry in &cfg.entries {
            if seen_ids.insert(entry.id.clone()) {
                layered.entries.push(entry.clone());
                file_entries.push((
                    entry.id.clone(),
                    HookFile::Project,
                    user_entries.contains(entry),
                ));
            }
        }
    }
    if let Some((cfg, _)) = &user {
        for entry in &cfg.entries {
            if seen_ids.insert(entry.id.clone()) {
                layered.entries.push(entry.clone());
                file_entries.push((entry.id.clone(), HookFile::User, false));
            }
        }
    }

    LayeredHooks {
        config: layered,
        file_entries,
        project_file: context.map(|(_, source)| source),
        user_file: user.map(|(_, source)| source),
    }
}

/// The hooks of the convention file at `path` and the file as read: one
/// read, whose bytes are both hashed and parsed. An absent, unreadable or
/// unparseable file states no hooks.
async fn read_hooks_config_from(path: std::path::PathBuf) -> Option<(HooksConfig, ReadHookSource)> {
    let bytes = match tokio::fs::read(&path).await {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            tracing::warn!("Failed to read hooks config at {}: {}", path.display(), err);
            return None;
        }
    };
    let sha256 = crate::HookSourceDigest::of(&bytes);
    let mut parsed = Config::default();
    let merged = std::str::from_utf8(&bytes)
        .map_err(|err| err.to_string())
        .and_then(|content| {
            parsed
                .merge_toml_str(content)
                .map_err(|err| err.to_string())
        });
    match merged {
        Ok(()) => Some((parsed.hooks, ReadHookSource { path, sha256 })),
        Err(err) => {
            tracing::warn!(
                "Failed to parse hooks config at {}: {}",
                path.display(),
                err
            );
            None
        }
    }
}

/// Build a default hook engine when at least one hook is configured.
pub fn create_default_hook_engine(hooks_config: HooksConfig) -> Option<Arc<dyn HookEngine>> {
    if hooks_config.entries.is_empty() {
        return None;
    }
    Some(Arc::new(DefaultHookEngine::new(hooks_config)))
}

/// Create a tool dispatcher with built-in tools enabled.
///
/// This is a convenience function for setting up an agent with Meerkat's
/// built-in task management tools. It automatically:
/// - Sets up an in-memory task store (non-persistent)
/// - Creates a composite dispatcher with the configured built-in tools
///
/// # Arguments
/// * `factory` - Agent wiring factory used for consistent dispatcher configuration
/// * `config` - Configuration for enabling/disabling built-in tools
/// * `shell_config` - Optional shell tool configuration
/// * `external` - Optional external dispatcher for additional tools (e.g., MCP router)
/// * `session_id` - Optional session ID for tracking tool usage
///
/// # Returns
/// An `Arc<dyn AgentToolDispatcher>` ready to use with `AgentBuilder::tools(...)`
/// before building through the facade factory pipeline.
///
/// For built-in async tools that must participate in a shared canonical ops
/// registry, use [`create_dispatcher_with_builtins_with_ops_lifecycle`] and pass
/// the same registry to `AgentBuilder::with_ops_lifecycle(...)`.
pub async fn create_dispatcher_with_builtins(
    factory: &AgentFactory,
    config: BuiltinToolConfig,
    shell_config: Option<ShellConfig>,
    external: Option<Arc<dyn AgentToolDispatcher>>,
    session_id: Option<String>,
) -> Result<Arc<dyn AgentToolDispatcher>, CompositeDispatcherError> {
    create_dispatcher_with_builtins_with_ops_lifecycle(
        factory,
        config,
        shell_config,
        external,
        session_id,
        None,
    )
    .await
}

/// Create a tool dispatcher with built-in tools enabled and an explicit ops registry.
///
/// When built-in async tools such as `shell` are enabled, pass the same registry
/// to [`meerkat_core::AgentBuilder::with_ops_lifecycle`] so async operations
/// resolve to canonical `AsyncOpRef`s owned by the caller's lifecycle registry.
pub async fn create_dispatcher_with_builtins_with_ops_lifecycle(
    factory: &AgentFactory,
    config: BuiltinToolConfig,
    shell_config: Option<ShellConfig>,
    external: Option<Arc<dyn AgentToolDispatcher>>,
    session_id: Option<String>,
    ops_lifecycle: Option<Arc<dyn OpsLifecycleRegistry>>,
) -> Result<Arc<dyn AgentToolDispatcher>, CompositeDispatcherError> {
    let store = Arc::new(MemoryTaskStore::new());
    factory
        .build_builtin_dispatcher(
            store,
            config,
            factory.project_root.clone(),
            shell_config,
            external,
            session_id,
            ops_lifecycle,
        )
        .await
}

/// Create a tool dispatcher with built-in tools and a file-backed task store.
///
/// This persists tasks to the provided path (explicit persistence).
pub async fn create_dispatcher_with_builtins_persisted(
    factory: &AgentFactory,
    config: BuiltinToolConfig,
    shell_config: Option<ShellConfig>,
    external: Option<Arc<dyn AgentToolDispatcher>>,
    session_id: Option<String>,
    task_store_path: impl AsRef<Path>,
) -> Result<Arc<dyn AgentToolDispatcher>, CompositeDispatcherError> {
    create_dispatcher_with_builtins_persisted_with_ops_lifecycle(
        factory,
        config,
        shell_config,
        external,
        session_id,
        task_store_path,
        None,
    )
    .await
}

/// Create a tool dispatcher with built-in tools, a file-backed task store,
/// and an explicit ops registry.
pub async fn create_dispatcher_with_builtins_persisted_with_ops_lifecycle(
    factory: &AgentFactory,
    config: BuiltinToolConfig,
    shell_config: Option<ShellConfig>,
    external: Option<Arc<dyn AgentToolDispatcher>>,
    session_id: Option<String>,
    task_store_path: impl AsRef<Path>,
    ops_lifecycle: Option<Arc<dyn OpsLifecycleRegistry>>,
) -> Result<Arc<dyn AgentToolDispatcher>, CompositeDispatcherError> {
    let store = Arc::new(FileTaskStore::new(task_store_path.as_ref().to_path_buf()));
    factory
        .build_builtin_dispatcher(
            store,
            config,
            factory.project_root.clone(),
            shell_config,
            external,
            session_id,
            ops_lifecycle,
        )
        .await
}

/// Create a tool dispatcher with built-ins using the nearest `.rkat` project root.
///
/// This is a convenience for explicit persistence inside the project.
///
/// If `factory.project_root` is set, it is used instead of scanning `cwd`.
pub async fn create_dispatcher_with_builtins_in_project(
    factory: &AgentFactory,
    config: BuiltinToolConfig,
    shell_config: Option<ShellConfig>,
    external: Option<Arc<dyn AgentToolDispatcher>>,
    session_id: Option<String>,
) -> Result<Arc<dyn AgentToolDispatcher>, CompositeDispatcherError> {
    create_dispatcher_with_builtins_in_project_with_ops_lifecycle(
        factory,
        config,
        shell_config,
        external,
        session_id,
        None,
    )
    .await
}

/// Create a built-in dispatcher using the nearest `.rkat` project root and an explicit ops registry.
pub async fn create_dispatcher_with_builtins_in_project_with_ops_lifecycle(
    factory: &AgentFactory,
    config: BuiltinToolConfig,
    shell_config: Option<ShellConfig>,
    external: Option<Arc<dyn AgentToolDispatcher>>,
    session_id: Option<String>,
    ops_lifecycle: Option<Arc<dyn OpsLifecycleRegistry>>,
) -> Result<Arc<dyn AgentToolDispatcher>, CompositeDispatcherError> {
    let project_root_override = factory.project_root.clone();
    let project_root = tokio::task::spawn_blocking(move || {
        if let Some(root) = project_root_override {
            ensure_rkat_dir(&root).map_err(CompositeDispatcherError::Io)?;
            return Ok::<_, CompositeDispatcherError>(root);
        }

        let cwd = std::env::current_dir().map_err(CompositeDispatcherError::Io)?;
        let project_root =
            find_project_root(&cwd).ok_or_else(|| CompositeDispatcherError::ToolInitFailed {
                name: "project_root".to_string(),
                message: "No .rkat directory found in current or parent directories".to_string(),
            })?;
        ensure_rkat_dir(&project_root).map_err(CompositeDispatcherError::Io)?;
        Ok(project_root)
    })
    .await
    .map_err(|e| CompositeDispatcherError::ToolInitFailed {
        name: "project_root".to_string(),
        message: format!("Failed to resolve project root: {e}"),
    })??;

    let store = Arc::new(FileTaskStore::in_project(&project_root));
    factory
        .build_builtin_dispatcher(
            store,
            config,
            Some(project_root),
            shell_config,
            external,
            session_id,
            ops_lifecycle,
        )
        .await
}

/// Create a tool dispatcher with only built-in task tools (no shell tools, no external tools).
///
/// This is a convenience wrapper around [`create_dispatcher_with_builtins`].
pub async fn create_builtins_dispatcher(
    factory: &AgentFactory,
    config: BuiltinToolConfig,
    session_id: Option<String>,
) -> Result<Arc<dyn AgentToolDispatcher>, CompositeDispatcherError> {
    create_dispatcher_with_builtins(factory, config, None, None, session_id).await
}

/// Create a tool dispatcher with only built-in task tools and an explicit ops registry.
pub async fn create_builtins_dispatcher_with_ops_lifecycle(
    factory: &AgentFactory,
    config: BuiltinToolConfig,
    session_id: Option<String>,
    ops_lifecycle: Option<Arc<dyn OpsLifecycleRegistry>>,
) -> Result<Arc<dyn AgentToolDispatcher>, CompositeDispatcherError> {
    create_dispatcher_with_builtins_with_ops_lifecycle(
        factory,
        config,
        None,
        None,
        session_id,
        ops_lifecycle,
    )
    .await
}

/// Create a tool dispatcher with built-in task and shell tools.
pub async fn create_shell_dispatcher(
    factory: &AgentFactory,
    config: BuiltinToolConfig,
    shell_config: ShellConfig,
    session_id: Option<String>,
) -> Result<Arc<dyn AgentToolDispatcher>, CompositeDispatcherError> {
    create_dispatcher_with_builtins(factory, config, Some(shell_config), None, session_id).await
}

/// Create a tool dispatcher with built-in task and shell tools and an explicit ops registry.
pub async fn create_shell_dispatcher_with_ops_lifecycle(
    factory: &AgentFactory,
    config: BuiltinToolConfig,
    shell_config: ShellConfig,
    session_id: Option<String>,
    ops_lifecycle: Option<Arc<dyn OpsLifecycleRegistry>>,
) -> Result<Arc<dyn AgentToolDispatcher>, CompositeDispatcherError> {
    create_dispatcher_with_builtins_with_ops_lifecycle(
        factory,
        config,
        Some(shell_config),
        None,
        session_id,
        ops_lifecycle,
    )
    .await
}

/// Build a comms runtime from the config and base directory.
///
/// - Inproc mode uses an in-memory runtime (no listeners).
/// - TCP/UDS modes require `config.comms.address` to be set.
///
/// Uses an empty silent-intents set. For silent intent support, use
/// [`build_comms_runtime_from_config_scoped_with_silent_intents`].
#[cfg(feature = "comms")]
pub async fn build_comms_runtime_from_config(
    config: &Config,
    base_dir: impl AsRef<Path>,
    comms_name: &str,
    peer_meta: Option<meerkat_core::PeerMeta>,
) -> Result<CommsRuntime, String> {
    build_comms_runtime_from_config_scoped(config, base_dir, comms_name, peer_meta, None).await
}

/// Build a comms runtime from config with optional inproc namespace isolation.
///
/// Uses an empty silent-intents set. For silent intent support, use
/// [`build_comms_runtime_from_config_scoped_with_silent_intents`].
#[cfg(feature = "comms")]
pub async fn build_comms_runtime_from_config_scoped(
    config: &Config,
    base_dir: impl AsRef<Path>,
    comms_name: &str,
    peer_meta: Option<meerkat_core::PeerMeta>,
    inproc_namespace: Option<String>,
) -> Result<CommsRuntime, String> {
    build_comms_runtime_from_config_scoped_with_silent_intents(
        config,
        base_dir,
        comms_name,
        peer_meta,
        inproc_namespace,
        std::sync::Arc::new(std::collections::HashSet::new()),
    )
    .await
}

#[cfg(feature = "comms")]
#[allow(clippy::implicit_hasher)]
pub async fn build_comms_runtime_from_config_scoped_with_silent_intents(
    config: &Config,
    base_dir: impl AsRef<Path>,
    comms_name: &str,
    peer_meta: Option<meerkat_core::PeerMeta>,
    inproc_namespace: Option<String>,
    silent_intents: std::sync::Arc<std::collections::HashSet<String>>,
) -> Result<CommsRuntime, String> {
    // Parse the optional event listener address (for external plain-text events)
    let event_listen_tcp = config
        .comms
        .event_address
        .as_ref()
        .map(|addr| {
            addr.parse()
                .map_err(|e| format!("Invalid event_address '{addr}': {e}"))
        })
        .transpose()?;

    let runtime = match config.comms.mode {
        CommsRuntimeMode::Inproc => CommsRuntime::inproc_only_with_silent_intents(
            comms_name,
            inproc_namespace.clone(),
            silent_intents.clone(),
        )
        .map_err(|e| format!("Failed to create inproc comms runtime: {e}"))?,
        CommsRuntimeMode::Tcp => {
            let address = config
                .comms
                .address
                .as_ref()
                .ok_or_else(|| "comms.address is required when comms.mode = tcp".to_string())?;
            let listen_tcp = address
                .parse()
                .map_err(|e| format!("Invalid comms TCP address '{address}': {e}"))?;
            let comms = CoreCommsConfig {
                enabled: true,
                name: comms_name.to_string(),
                inproc_namespace: inproc_namespace.clone(),
                listen_tcp: Some(listen_tcp),
                advertise_address: config.comms.advertise_address.clone(),
                auth: config.comms.auth,
                require_peer_auth: config.comms.require_peer_auth,
                event_listen_tcp,
                pairing_password: config.comms.pairing_password.clone(),
                ..Default::default()
            };
            let resolved = comms.resolve_paths(base_dir.as_ref());
            let mut rt = CommsRuntime::new_with_silent_intents(resolved, silent_intents.clone())
                .await
                .map_err(|e| format!("Failed to create comms runtime: {e}"))?;
            rt.start_listeners()
                .await
                .map_err(|e| format!("Failed to start comms listeners: {e}"))?;
            rt
        }
        CommsRuntimeMode::Uds => {
            let address = config
                .comms
                .address
                .as_ref()
                .ok_or_else(|| "comms.address is required when comms.mode = uds".to_string())?;
            let comms = CoreCommsConfig {
                enabled: true,
                name: comms_name.to_string(),
                inproc_namespace: inproc_namespace.clone(),
                listen_uds: Some(std::path::PathBuf::from(address)),
                auth: config.comms.auth,
                require_peer_auth: config.comms.require_peer_auth,
                event_listen_tcp,
                pairing_password: config.comms.pairing_password.clone(),
                ..Default::default()
            };
            let resolved = comms.resolve_paths(base_dir.as_ref());
            let mut rt = CommsRuntime::new_with_silent_intents(resolved, silent_intents.clone())
                .await
                .map_err(|e| format!("Failed to create comms runtime: {e}"))?;
            rt.start_listeners()
                .await
                .map_err(|e| format!("Failed to start comms listeners: {e}"))?;
            rt
        }
    };

    if let Some(meta) = peer_meta {
        runtime.set_peer_meta(meta);
    }

    Ok(runtime)
}

#[cfg(feature = "comms")]
#[allow(clippy::implicit_hasher, clippy::too_many_arguments)]
pub async fn build_session_scoped_comms_runtime_from_config_scoped_with_silent_intents(
    config: &Config,
    base_dir: impl AsRef<Path>,
    user_config_root: Option<&Path>,
    comms_name: &str,
    peer_meta: Option<meerkat_core::PeerMeta>,
    inproc_namespace: Option<String>,
    session_id: &meerkat_core::SessionId,
    silent_intents: std::sync::Arc<std::collections::HashSet<String>>,
    session_claim_handle: std::sync::Arc<dyn meerkat_core::handles::SessionClaimHandle>,
) -> Result<CommsRuntime, String> {
    build_session_scoped_comms_runtime_from_config_scoped_with_silent_intents_typed(
        config,
        base_dir,
        user_config_root,
        comms_name,
        peer_meta,
        inproc_namespace,
        session_id,
        silent_intents,
        session_claim_handle,
        false,
    )
    .await
    .map_err(|error| match error {
        BuildAgentError::Comms(message) => message,
        other => other.to_string(),
    })
}

#[cfg(feature = "comms")]
fn session_scoped_comms_error(
    context: &'static str,
    error: meerkat_comms::CommsRuntimeError,
) -> BuildAgentError {
    match error {
        meerkat_comms::CommsRuntimeError::SessionIdentityInUse(session_id) => {
            BuildAgentError::SessionIdentityInUse(session_id)
        }
        other => BuildAgentError::Comms(format!("{context}: {other}")),
    }
}

/// The session's own comms runtime, built from the realm config.
///
/// `hold_listener_accept` binds a socket mode's listeners with their accept
/// held ([`CommsRuntime::hold_listener_accept_for_unstarted_runtime`]): the
/// host that asked restores the session's trust rows after the build and
/// releases the listeners then. Inproc mode has no listener and ignores it.
#[cfg(feature = "comms")]
#[allow(clippy::implicit_hasher, clippy::too_many_arguments)]
pub(crate) async fn build_session_scoped_comms_runtime_from_config_scoped_with_silent_intents_typed(
    config: &Config,
    base_dir: impl AsRef<Path>,
    user_config_root: Option<&Path>,
    comms_name: &str,
    peer_meta: Option<meerkat_core::PeerMeta>,
    inproc_namespace: Option<String>,
    session_id: &meerkat_core::SessionId,
    silent_intents: std::sync::Arc<std::collections::HashSet<String>>,
    session_claim_handle: std::sync::Arc<dyn meerkat_core::handles::SessionClaimHandle>,
    hold_listener_accept: bool,
) -> Result<CommsRuntime, BuildAgentError> {
    let event_listen_tcp = config
        .comms
        .event_address
        .as_ref()
        .map(|addr| {
            addr.parse()
                .map_err(|e| format!("Invalid event_address '{addr}': {e}"))
        })
        .transpose()
        .map_err(BuildAgentError::Config)?;

    let runtime = match config.comms.mode {
        CommsRuntimeMode::Inproc => CommsRuntime::inproc_only_session_scoped_with_silent_intents(
            comms_name,
            inproc_namespace.clone(),
            canonical_session_comms_identity_root(user_config_root)
                .map_err(BuildAgentError::Config)?,
            session_id,
            silent_intents.clone(),
            session_claim_handle,
        )
        .await
        .map_err(|error| {
            session_scoped_comms_error("Failed to create inproc comms runtime", error)
        })?,
        CommsRuntimeMode::Tcp => {
            let address = config.comms.address.as_ref().ok_or_else(|| {
                BuildAgentError::Config(
                    "comms.address is required when comms.mode = tcp".to_string(),
                )
            })?;
            let listen_tcp = address.parse().map_err(|e| {
                BuildAgentError::Config(format!("Invalid comms TCP address '{address}': {e}"))
            })?;
            let comms = CoreCommsConfig {
                enabled: true,
                name: comms_name.to_string(),
                inproc_namespace: inproc_namespace.clone(),
                listen_tcp: Some(listen_tcp),
                advertise_address: config.comms.advertise_address.clone(),
                auth: config.comms.auth,
                event_listen_tcp,
                pairing_password: config.comms.pairing_password.clone(),
                ..Default::default()
            };
            let resolved = comms.resolve_paths(base_dir.as_ref());
            let mut rt = CommsRuntime::new_with_silent_intents(resolved, silent_intents.clone())
                .await
                .map_err(|error| {
                    session_scoped_comms_error("Failed to create comms runtime", error)
                })?;
            if hold_listener_accept {
                rt.hold_listener_accept_for_unstarted_runtime()
                    .map_err(|error| {
                        session_scoped_comms_error("Failed to hold comms listeners", error)
                    })?;
            }
            rt.start_listeners().await.map_err(|error| {
                session_scoped_comms_error("Failed to start comms listeners", error)
            })?;
            rt
        }
        CommsRuntimeMode::Uds => {
            let address = config.comms.address.as_ref().ok_or_else(|| {
                BuildAgentError::Config(
                    "comms.address is required when comms.mode = uds".to_string(),
                )
            })?;
            let comms = CoreCommsConfig {
                enabled: true,
                name: comms_name.to_string(),
                inproc_namespace: inproc_namespace.clone(),
                listen_uds: Some(std::path::PathBuf::from(address)),
                auth: config.comms.auth,
                event_listen_tcp,
                pairing_password: config.comms.pairing_password.clone(),
                ..Default::default()
            };
            let resolved = comms.resolve_paths(base_dir.as_ref());
            let mut rt = CommsRuntime::new_with_silent_intents(resolved, silent_intents.clone())
                .await
                .map_err(|error| {
                    session_scoped_comms_error("Failed to create comms runtime", error)
                })?;
            if hold_listener_accept {
                rt.hold_listener_accept_for_unstarted_runtime()
                    .map_err(|error| {
                        session_scoped_comms_error("Failed to hold comms listeners", error)
                    })?;
            }
            rt.start_listeners().await.map_err(|error| {
                session_scoped_comms_error("Failed to start comms listeners", error)
            })?;
            rt
        }
    };

    if let Some(meta) = peer_meta {
        runtime.set_peer_meta(meta);
    }

    Ok(runtime)
}

// compose_tools_with_comms moved to lib.rs for wasm32 availability

/// Configuration for the SDK event logger helper.
#[derive(Debug, Clone, Copy, Default)]
pub struct EventLoggerConfig {
    pub verbose: bool,
    pub stream: bool,
}

/// Spawn an event logger that mirrors CLI verbose/stream behavior.
pub fn spawn_event_logger(
    mut agent_event_rx: mpsc::Receiver<AgentEvent>,
    config: EventLoggerConfig,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        use std::io::Write;

        while let Some(event) = agent_event_rx.recv().await {
            if config.stream
                && let AgentEvent::TextDelta { delta, .. } = &event
            {
                print!("{delta}");
                let _ = std::io::stdout().flush();
            }

            if !config.verbose {
                continue;
            }

            if let Some(line) = format_verbose_event(&event) {
                eprintln!("{line}");
            }
        }
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use meerkat_core::ToolCallView;
    use meerkat_core::ToolError;
    use meerkat_core::ops_lifecycle::OpsLifecycleRegistry;
    use meerkat_core::{
        HookAdapterConfig, HookCapability, HookEntryConfig, HookExecutionMode, HookId, HookPoint,
        HookRuntimeKind,
    };
    use std::path::Path;

    #[cfg(all(feature = "comms", not(target_arch = "wasm32")))]
    fn trusted_descriptor(
        name: &str,
        pubkey: meerkat_comms::identity::PubKey,
        address: meerkat_core::comms::PeerAddress,
    ) -> meerkat_core::comms::TrustedPeerDescriptor {
        meerkat_core::comms::TrustedPeerDescriptor {
            peer_id: pubkey.to_peer_id(),
            name: meerkat_core::comms::PeerName::new(name.to_string()).expect("valid peer name"),
            address,
            pubkey: *pubkey.as_bytes(),
        }
    }

    #[cfg(all(feature = "comms", not(target_arch = "wasm32")))]
    fn peer_route(
        name: &str,
        pubkey: meerkat_comms::identity::PubKey,
    ) -> meerkat_core::comms::PeerRoute {
        meerkat_core::comms::PeerRoute::with_display_name(
            pubkey.to_peer_id(),
            meerkat_core::comms::PeerName::new(name.to_string()).expect("valid peer name"),
        )
    }

    #[cfg(all(feature = "comms", not(target_arch = "wasm32")))]
    async fn add_generated_peer_projection_trust(
        runtime: Arc<CommsRuntime>,
        peer: meerkat_core::comms::TrustedPeerDescriptor,
        context: &'static str,
    ) {
        let endpoint = meerkat_runtime::meerkat_machine::dsl::PeerEndpoint::from(&peer);
        let machine = Arc::new(meerkat_runtime::MeerkatMachine::ephemeral());
        let session_id = meerkat_core::SessionId::new();
        let bindings = machine
            .prepare_bindings(session_id.clone())
            .await
            .unwrap_or_else(|error| panic!("{context}: prepare bindings failed: {error}"));
        bindings
            .install_peer_comms_on(runtime.as_ref())
            .unwrap_or_else(|error| panic!("{context}: install peer-comms handle failed: {error}"));
        let comms_runtime: Arc<dyn meerkat_core::agent::CommsRuntime> = runtime;
        machine
            .stage_add_direct_peer_endpoint(&session_id, endpoint, comms_runtime)
            .await
            .unwrap_or_else(|error| panic!("{context}: {error}"));
    }

    #[cfg(all(feature = "comms", not(target_arch = "wasm32")))]
    #[tokio::test]
    async fn sdk_tcp_runtime_fails_closed_before_session_machine_handle() {
        use meerkat_core::agent::CommsRuntime as CoreCommsRuntime;
        use meerkat_core::comms::CommsCommand;

        let temp = tempfile::tempdir().expect("tempdir");
        let suffix = meerkat_core::SessionId::new().to_string();
        let sender_name = format!("sdk-pre-authority-sender-{suffix}");
        let receiver_name = format!("sdk-pre-authority-receiver-{suffix}");
        let sender = Arc::new(CommsRuntime::inproc_only(&sender_name).expect("sender runtime"));
        let mut config = Config::default();
        config.comms.mode = CommsRuntimeMode::Tcp;
        config.comms.address = Some("127.0.0.1:0".to_string());
        config.comms.require_peer_auth = false;

        let receiver = build_comms_runtime_from_config(&config, temp.path(), &receiver_name, None)
            .await
            .expect("sdk tcp runtime");

        assert!(
            receiver.peer_comms_handle().is_none(),
            "fixture must prove the pre-handle ingress path is closed"
        );

        add_generated_peer_projection_trust(
            Arc::clone(&sender),
            trusted_descriptor(
                &receiver_name,
                receiver.public_key(),
                meerkat_core::comms::PeerAddress::new(
                    meerkat_core::comms::PeerTransport::Inproc,
                    receiver_name.clone(),
                ),
            ),
            "sender trusts receiver",
        )
        .await;

        let result = CoreCommsRuntime::send(
            sender.as_ref(),
            CommsCommand::PeerMessage {
                objective_id: None,
                content_taint: None,
                blocks: None,
                to: peer_route(&receiver_name, receiver.public_key()),
                body: "must not pass sdk local ingress classifier".to_string(),
                handling_mode: meerkat_core::types::HandlingMode::Queue,
                in_reply_to: None,
            },
        )
        .await;

        assert!(matches!(
            result,
            Err(meerkat_core::comms::SendError::AdmissionDropped {
                reason: meerkat_core::comms::AdmissionDropReason::ClassificationRejected
            })
        ));
        assert!(
            CoreCommsRuntime::handoff_volatile_peer_input_candidates(&receiver)
                .await
                .expect("exact volatile SDK handoff")
                .is_empty(),
            "pre-handle SDK-built runtime must not enqueue peer ingress"
        );
    }

    async fn dispatch_json(
        dispatcher: &dyn AgentToolDispatcher,
        name: &str,
        args: serde_json::Value,
    ) -> Result<serde_json::Value, ToolError> {
        let args_raw =
            serde_json::value::RawValue::from_string(args.to_string()).expect("valid args json");
        let call = ToolCallView {
            id: "test-1",
            name,
            args: &args_raw,
        };
        let outcome = dispatcher.dispatch(call).await?;
        let text = outcome.result.text_content();
        serde_json::from_str(&text).or(Ok(serde_json::Value::String(text)))
    }

    async fn dispatch_outcome(
        dispatcher: &dyn AgentToolDispatcher,
        name: &str,
        args: serde_json::Value,
    ) -> Result<meerkat_core::ops::ToolDispatchOutcome, ToolError> {
        let args_raw =
            serde_json::value::RawValue::from_string(args.to_string()).expect("valid args json");
        let call = ToolCallView {
            id: "test-outcome",
            name,
            args: &args_raw,
        };
        dispatcher.dispatch(call).await
    }

    #[tokio::test]
    async fn test_builtin_tools_dispatch() {
        let temp_dir = tempfile::tempdir().unwrap();
        let factory = AgentFactory::new(temp_dir.path().join("sessions"));
        let dispatcher = create_builtins_dispatcher(&factory, BuiltinToolConfig::default(), None)
            .await
            .unwrap();

        // Create a task
        let args = serde_json::json!({
            "subject": "Integration test task",
            "description": "Testing the builtin dispatcher"
        });
        let result = dispatch_json(dispatcher.as_ref(), "task_create", args).await;
        assert!(result.is_ok());

        let task = result.unwrap();
        assert!(task.get("id").is_some());
        assert_eq!(task.get("subject").unwrap(), "Integration test task");

        // List tasks - returns an array directly
        let list_result =
            dispatch_json(dispatcher.as_ref(), "task_list", serde_json::json!({})).await;
        assert!(list_result.is_ok());
        let list = list_result.unwrap();
        assert!(list.is_array());
        let tasks = list.as_array().unwrap();
        assert_eq!(tasks.len(), 1);
    }

    #[tokio::test]
    async fn test_create_dispatcher_in_project_dir() {
        // Test the helper function (uses tempdir to avoid polluting the workspace).
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path().to_path_buf();

        // Create a .rkat directory to mark it as a project
        std::fs::create_dir_all(temp_path.join(".rkat")).unwrap();

        let factory = AgentFactory::new(temp_path.join(".rkat").join("sessions"))
            .project_root(temp_path.clone());

        let dispatcher = create_dispatcher_with_builtins_in_project(
            &factory,
            BuiltinToolConfig::default(),
            None,
            None,
            Some("test-123".to_string()),
        )
        .await
        .unwrap();

        let tools = dispatcher.tools();
        assert!(tools.iter().any(|t| t.name == "task_create"));
        assert!(tools.iter().any(|t| t.name == "datetime"));
        assert!(!tools.iter().any(|t| t.name == "wait"));

        let _ = dispatch_json(
            dispatcher.as_ref(),
            "task_create",
            serde_json::json!({"subject":"Test","description":"Persist"}),
        )
        .await
        .unwrap();

        // Verify tasks.json was created in .rkat directory.
        let tasks_file = temp_path.join(".rkat").join("tasks.json");
        assert!(tasks_file.exists(), "tasks.json should be created");
    }

    #[tokio::test]
    async fn test_builtin_tools_in_project_dir() {
        // Test using FileTaskStore in a temp directory
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path();

        // Create the .rkat directory
        ensure_rkat_dir(temp_path).unwrap();

        let factory = AgentFactory::new(temp_path.join(".rkat").join("sessions"));
        let tasks_file = temp_path.join(".rkat").join("tasks.json");
        let dispatcher = create_dispatcher_with_builtins_persisted(
            &factory,
            BuiltinToolConfig::default(),
            None,
            None,
            Some("file-test-session".to_string()),
            &tasks_file,
        )
        .await
        .unwrap();

        // Create a task
        let create_result = dispatch_json(
            dispatcher.as_ref(),
            "task_create",
            serde_json::json!({
                "subject": "File store test",
                "description": "Testing with real file storage"
            }),
        )
        .await;
        assert!(create_result.is_ok());

        let task = create_result.unwrap();
        let task_id = task.get("id").unwrap().as_str().unwrap();
        assert_eq!(task.get("created_by_session").unwrap(), "file-test-session");

        // Verify tasks.json was created in .rkat directory
        assert!(tasks_file.exists(), "tasks.json should be created");

        // Get the task back
        let get_result = dispatch_json(
            dispatcher.as_ref(),
            "task_get",
            serde_json::json!({"id": task_id}),
        )
        .await;
        assert!(get_result.is_ok());
        let retrieved = get_result.unwrap();
        assert_eq!(retrieved.get("subject").unwrap(), "File store test");
    }

    #[tokio::test]
    async fn shell_dispatcher_with_ops_lifecycle_still_requires_durable_storage() {
        let temp_dir = tempfile::tempdir().unwrap();
        let factory = AgentFactory::new(temp_dir.path().join("sessions"));
        let shell_config =
            meerkat_tools::builtin::shell::ShellConfig::with_project_root(temp_dir.path().into());
        let mut config = BuiltinToolConfig::default();
        config.policy.enable.insert("shell".to_string());
        config.policy.enable.insert("shell_job_cancel".to_string());
        let registry: Arc<dyn OpsLifecycleRegistry> =
            Arc::new(meerkat_runtime::RuntimeOpsLifecycleRegistry::new());

        let dispatcher = create_shell_dispatcher_with_ops_lifecycle(
            &factory,
            config,
            shell_config,
            Some(meerkat_core::types::SessionId::new().to_string()),
            Some(Arc::clone(&registry)),
        )
        .await
        .unwrap();

        let error = dispatch_outcome(
            dispatcher.as_ref(),
            "shell",
            serde_json::json!({
                "command": "sleep 60",
                "background": true
            }),
        )
        .await
        .expect_err("operation binding without durable stores must fail closed");
        assert!(
            error.to_string().contains("durable storage binding"),
            "unexpected detached-shell error: {error}"
        );
    }

    #[test]
    fn test_create_default_hook_engine_none_when_no_entries() {
        assert!(create_default_hook_engine(HooksConfig::default()).is_none());
    }

    #[test]
    fn test_create_default_hook_engine_some_when_entries_exist() {
        let hooks = HooksConfig {
            entries: vec![HookEntryConfig {
                id: HookId::new("sdk-hook"),
                point: HookPoint::TurnBoundary,
                mode: HookExecutionMode::Foreground,
                capability: HookCapability::Observe,
                runtime: HookAdapterConfig::from_kind_and_value(
                    HookRuntimeKind::InProcess,
                    Some(serde_json::json!({"name":"sdk_hook"})),
                )
                .expect("in-process adapter config"),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(create_default_hook_engine(hooks).is_some());
    }

    fn mk_hook(id: &str, command: &str) -> HookEntryConfig {
        HookEntryConfig {
            id: HookId::new(id),
            point: HookPoint::TurnBoundary,
            mode: HookExecutionMode::Foreground,
            capability: HookCapability::Observe,
            runtime: HookAdapterConfig::from_kind_and_value(
                HookRuntimeKind::Command,
                Some(serde_json::json!({ "command": command })),
            )
            .expect("command adapter config"),
            ..Default::default()
        }
    }

    async fn write_config_with_hooks(root: &Path, hooks: Vec<HookEntryConfig>) {
        let mut cfg = Config::default();
        cfg.hooks.entries = hooks;
        let payload = toml::to_string(&cfg).expect("serialize config");
        let dir = root.join(".rkat");
        tokio::fs::create_dir_all(&dir)
            .await
            .expect("create .rkat dir");
        tokio::fs::write(dir.join("config.toml"), payload)
            .await
            .expect("write config");
    }

    #[tokio::test]
    async fn resolve_layered_hooks_respects_precedence() {
        let temp = tempfile::tempdir().expect("tempdir");
        let user_root = temp.path().join("user");
        let context_root = temp.path().join("context");
        tokio::fs::create_dir_all(&user_root)
            .await
            .expect("user root");
        tokio::fs::create_dir_all(&context_root)
            .await
            .expect("context root");

        write_config_with_hooks(
            &user_root,
            vec![mk_hook("dup", "echo user"), mk_hook("u", "echo u")],
        )
        .await;
        write_config_with_hooks(
            &context_root,
            vec![mk_hook("dup", "echo context"), mk_hook("c", "echo c")],
        )
        .await;

        let mut active = Config::default();
        active.hooks.entries = vec![mk_hook("dup", "echo active"), mk_hook("a", "echo a")];

        let resolved =
            resolve_layered_hooks_config(Some(&context_root), Some(&user_root), &active).await;
        let ids: Vec<String> = resolved.entries.iter().map(|h| h.id.0.clone()).collect();
        assert_eq!(ids, vec!["dup", "a", "c", "u"]);

        let first_runtime = &resolved.entries[0].runtime;
        match first_runtime {
            HookAdapterConfig::Command(command) => {
                assert_eq!(command.command, "echo active");
            }
            other => panic!("expected command adapter, got {other:?}"),
        }
    }

    /// Each convention file is decided once however many entries it
    /// states; every entry of the untrusted project file is refused, and
    /// the trusted user file's entries are not.
    #[tokio::test]
    async fn untrusted_entries_decides_each_file_once() {
        let temp = tempfile::tempdir().expect("tempdir");
        let user_root = temp.path().join("user");
        let context_root = temp.path().join("context");
        write_config_with_hooks(
            &context_root,
            vec![
                mk_hook("p0", "echo p0"),
                mk_hook("p1", "echo p1"),
                mk_hook("p2", "echo p2"),
            ],
        )
        .await;
        write_config_with_hooks(
            &user_root,
            vec![mk_hook("u0", "echo u0"), mk_hook("u1", "echo u1")],
        )
        .await;
        let project_file = context_root.join(".rkat").join("config.toml");

        let layered =
            resolve_layered_hooks(Some(&context_root), Some(&user_root), &Config::default()).await;
        let asked = std::sync::Mutex::new(Vec::new());
        let refused = layered.untrusted_entries(|source| {
            asked.lock().unwrap().push(source.path.to_path_buf());
            source.path == project_file
        });

        let mut asked = asked.into_inner().unwrap();
        asked.sort();
        let mut expected = vec![project_file, user_root.join(".rkat").join("config.toml")];
        expected.sort();
        assert_eq!(asked, expected);
        assert_eq!(
            refused,
            vec![HookId::new("p0"), HookId::new("p1"), HookId::new("p2")]
        );
    }

    /// A project file whose every entry the build config shadows is still
    /// decided once: the build read it, and the trust's contract is once
    /// per read source. Nothing is refused, since no entry of it survived.
    #[tokio::test]
    async fn untrusted_entries_decides_a_fully_shadowed_project_file_once() {
        let temp = tempfile::tempdir().expect("tempdir");
        let context_root = temp.path().join("context");
        write_config_with_hooks(&context_root, vec![mk_hook("p0", "echo project")]).await;
        let project_file = context_root.join(".rkat").join("config.toml");
        let mut config = Config::default();
        config.hooks.entries = vec![mk_hook("p0", "echo build")];

        let layered = resolve_layered_hooks(Some(&context_root), None, &config).await;
        let asked = std::sync::Mutex::new(Vec::new());
        let refused = layered.untrusted_entries(|source| {
            asked.lock().unwrap().push(source.path.to_path_buf());
            true
        });

        assert_eq!(asked.into_inner().unwrap(), vec![project_file]);
        assert!(refused.is_empty(), "{refused:?}");
    }

    #[tokio::test]
    async fn resolve_layered_hooks_without_roots_uses_active_only() {
        let mut active = Config::default();
        active.hooks.entries = vec![mk_hook("only-active", "echo active")];
        let resolved = resolve_layered_hooks_config(None, None, &active).await;
        assert_eq!(resolved.entries.len(), 1);
        assert_eq!(resolved.entries[0].id.0, "only-active");
    }
}
