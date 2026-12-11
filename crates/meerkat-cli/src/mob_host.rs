//! `rkat mob host` — the mob member-host daemon (multi-host mobs D6,
//! §7.2 steps 1 & 3, §21.3).
//!
//! Composition order (the rkat-rpc main template with the R2 corrections):
//! realm (workspace-derived; `--isolated` typed-rejects) → realm lease →
//! persistence + chain-composed config (`[mob_host]`, flags override file) →
//! factory + runtime-backed session service + `MeerkatMachine` → optional
//! live plane → host
//! identity (0700 dir / 0600 key) → host comms runtime (no listener of its
//! own) → reserve host TCP address without listening → `MobHostActor`
//! (recover-or-create, token mint, descriptor publish, initial member revival,
//! maintenance, responder readiness) → start host acceptor → member observation
//! recovery → schedule host (real session-target
//! delivery + actor-projected member identities) → run until SIGINT/SIGTERM →
//! shutdown in reverse.

use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::watch;

use meerkat::surface::{SurfaceScheduleMobHost, spawn_runtime_backed_schedule_host_with_mobs};
use meerkat::{AgentFactory, LlmIdentityPreflightError, ScheduleToolDispatcher};
use meerkat::{FactoryAgentBuilder, PersistentSessionService};
use meerkat_core::config::MobHostConfig;
use meerkat_core::connection::{
    CredentialSourceSpec, resolve_auth_binding_candidates_for_provider,
};
use meerkat_core::service::SessionBuildOptions;
use meerkat_core::{Config, Provider, RealmId};
use meerkat_core::{RealmConfig, RealmSelection};
use meerkat_mob::ForkedParticipantSourceRuntime;
use meerkat_mob::runtime::host_actor::{
    HostCapabilityFacts, HostDescriptorSink, MobHostActorConfig, MobHostActorOptions,
    ProviderPresenceProbe, ProviderPresenceProbeError, RuntimeStoreHostBindingPersistence,
    build_host_comms_runtime, spawn_mob_host_actor_with_options,
};
use meerkat_mob::runtime::host_materialize::{
    HostMemberSubstrate, MaterializeLlmPreflightOutcome, MaterializePreflightProbe,
};
use meerkat_mob::runtime::host_observation::{HostMemberObservation, HostObservationProjection};
use meerkat_mob::runtime::{
    HostObservationScheduleMobHost, HostResidentScheduleWriteJudge, MobSessionService,
};
use meerkat_rpc::secure_rpc::{TcpBindPolicy, validate_tcp_bind_policy};
use meerkat_store::{RealmBackend, RealmOrigin};

use crate::{RuntimeScope, shutdown_signal};

/// CLI arguments for `rkat mob host` (flags override `[mob_host]` file
/// values per the layered config doctrine, DEC-P2-11).
#[derive(Clone, Default)]
pub(crate) struct MobHostArgs {
    pub listen_tcp: Option<String>,
    pub advertise_tcp: Option<String>,
    pub live_ws: Option<String>,
    pub live_ws_advertise: Option<String>,
    pub identity_dir: Option<PathBuf>,
    pub descriptor_out: Option<PathBuf>,
    pub allow_remote: bool,
    /// Declare that members placed on this host may act on work orders
    /// offered to them. A flag only: no `[mob_host]` key sets it.
    pub member_work_orders: bool,
    pub pairing_password: Option<String>,
    pub pairing_password_env: Option<String>,
    pub pairing_password_file: Option<PathBuf>,
}

impl std::fmt::Debug for MobHostArgs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MobHostArgs")
            .field("listen_tcp", &self.listen_tcp)
            .field("advertise_tcp", &self.advertise_tcp)
            .field("live_ws", &self.live_ws)
            .field("live_ws_advertise", &self.live_ws_advertise)
            .field("identity_dir", &self.identity_dir)
            .field("descriptor_out", &self.descriptor_out)
            .field("allow_remote", &self.allow_remote)
            .field("member_work_orders", &self.member_work_orders)
            .field(
                "pairing_password",
                &self.pairing_password.as_ref().map(|_| "[REDACTED]"),
            )
            .field("pairing_password_env", &self.pairing_password_env)
            .field("pairing_password_file", &self.pairing_password_file)
            .finish()
    }
}

/// Typed startup refusals for the daemon — every one fires BEFORE any side
/// effect on the realm.
#[derive(Debug, thiserror::Error)]
pub(crate) enum MobHostStartupError {
    #[error(
        "rkat mob host cannot run under an isolated realm: the daemon's bind facts and \
         host identity must survive restarts (R2); pass --realm or run inside a workspace"
    )]
    IsolatedRealmUnsupported,
    #[error(
        "--live-ws requires --live-ws-advertise (or [mob_host].live_ws_advertise): the \
             advertised live URL is a bind-ceremony fact and is never derived from the local \
             bind address on a multi-host daemon (DL6)"
    )]
    LiveWsAdvertiseRequired,
    #[error("invalid live-ws advertise URL '{url}': must be an absolute ws:// or wss:// base URL")]
    LiveWsAdvertiseInvalid { url: String },
    #[error("invalid [mob_host].{field}: value must be greater than zero")]
    ResourceBoundZero { field: &'static str },
    #[error(
        "use only one of --pairing-password, --pairing-password-env, or --pairing-password-file"
    )]
    PairingPasswordSourceConflict,
    #[error("failed to read environment variable '{name}' for mob host pairing password: {detail}")]
    PairingPasswordEnv { name: String, detail: String },
    #[error("failed to read mob host pairing password file '{}': {detail}", path.display())]
    PairingPasswordFile { path: PathBuf, detail: String },
    #[error("invalid mob host pairing password: {detail}")]
    PairingPasswordInvalid { detail: String },
    #[error(
        "mob host pairing may listen only on a loopback address; use the 0600 descriptor out-of-band or tunnel a loopback listener (got {addr})"
    )]
    PairingRequiresLoopback { addr: std::net::SocketAddr },
    #[cfg(not(feature = "openai-realtime"))]
    #[error(
        "a live transport is configured but this rkat build does not include the \
         openai-realtime feature"
    )]
    LiveTransportUnavailable,
    #[error(transparent)]
    TcpBindPolicy(#[from] meerkat_rpc::secure_rpc::TcpBindPolicyError),
    #[error("mob host credential backend unavailable: {detail}")]
    CredentialBackend { detail: String },
}

/// Owns a spawned startup side effect until normal shutdown. Any later `?`
/// aborts the task before returning, so a failed host transaction cannot
/// detach a listener and keep its port bound inside the calling runtime.
#[cfg(feature = "openai-realtime")]
struct AbortOnDropTask<T> {
    handle: Option<tokio::task::JoinHandle<T>>,
}

#[cfg(feature = "openai-realtime")]
impl<T> AbortOnDropTask<T> {
    fn new(handle: tokio::task::JoinHandle<T>) -> Self {
        Self {
            handle: Some(handle),
        }
    }

    async fn abort_and_join(mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
            let _ = handle.await;
        }
    }
}

#[cfg(feature = "openai-realtime")]
impl<T> Drop for AbortOnDropTask<T> {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }
}

/// Effective daemon composition after flag-over-file resolution.
#[derive(Clone, PartialEq)]
pub(crate) struct ResolvedMobHostComposition {
    pub listen_tcp: String,
    pub advertise_tcp: Option<String>,
    pub live_ws: Option<String>,
    pub live_ws_advertise: Option<String>,
    pub identity_dir: PathBuf,
    pub descriptor_out: PathBuf,
    pub max_connections: Option<usize>,
    pub read_deadline: Option<Duration>,
    pub pairing_rate: Option<u32>,
    pub live_buffer_events: Option<NonZeroUsize>,
    pub pairing_password: Option<String>,
}

impl std::fmt::Debug for ResolvedMobHostComposition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResolvedMobHostComposition")
            .field("listen_tcp", &self.listen_tcp)
            .field("advertise_tcp", &self.advertise_tcp)
            .field("live_ws", &self.live_ws)
            .field("live_ws_advertise", &self.live_ws_advertise)
            .field("identity_dir", &self.identity_dir)
            .field("descriptor_out", &self.descriptor_out)
            .field("max_connections", &self.max_connections)
            .field("read_deadline", &self.read_deadline)
            .field("pairing_rate", &self.pairing_rate)
            .field("live_buffer_events", &self.live_buffer_events)
            .field(
                "pairing_password",
                &self.pairing_password.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

fn has_nonempty_ws_authority(url: &str) -> bool {
    let Some((scheme, remainder)) = url.split_once("://") else {
        return false;
    };
    if !matches!(scheme.to_ascii_lowercase().as_str(), "ws" | "wss") {
        return false;
    }
    let authority_end = remainder.find(['/', '?', '#']).unwrap_or(remainder.len());
    authority_end > 0
}

/// Flags override file values; absent both, the documented defaults apply.
pub(crate) fn resolve_mob_host_composition(
    args: &MobHostArgs,
    file: &MobHostConfig,
    state_root: &std::path::Path,
) -> Result<ResolvedMobHostComposition, MobHostStartupError> {
    let listen_tcp = args
        .listen_tcp
        .clone()
        .or_else(|| file.listen_tcp.clone())
        .unwrap_or_else(|| "127.0.0.1:0".to_string());
    let advertise_tcp = args
        .advertise_tcp
        .clone()
        .or_else(|| file.advertise_tcp.clone());
    let live_ws = args.live_ws.clone().or_else(|| file.live_ws.clone());
    let mut live_ws_advertise = args
        .live_ws_advertise
        .clone()
        .or_else(|| file.live_ws_advertise.clone());
    if live_ws.is_some() {
        let Some(url) = live_ws_advertise.as_deref() else {
            return Err(MobHostStartupError::LiveWsAdvertiseRequired);
        };
        let trimmed_url = url.trim();
        if !has_nonempty_ws_authority(trimmed_url) {
            return Err(MobHostStartupError::LiveWsAdvertiseInvalid {
                url: url.to_string(),
            });
        }
        let parsed = url::Url::parse(trimmed_url).map_err(|_| {
            MobHostStartupError::LiveWsAdvertiseInvalid {
                url: url.to_string(),
            }
        })?;
        if !matches!(parsed.scheme(), "ws" | "wss")
            || parsed.cannot_be_a_base()
            || parsed.host_str().is_none_or(|host| host.is_empty())
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(MobHostStartupError::LiveWsAdvertiseInvalid {
                url: url.to_string(),
            });
        }
        let canonical_live_ws_advertise = parsed.as_str().trim_end_matches('/').to_string();
        live_ws_advertise = Some(canonical_live_ws_advertise);
    }
    if file.max_connections == Some(0) {
        return Err(MobHostStartupError::ResourceBoundZero {
            field: "max_connections",
        });
    }
    if file.read_deadline_ms == Some(0) {
        return Err(MobHostStartupError::ResourceBoundZero {
            field: "read_deadline_ms",
        });
    }
    let live_buffer_events = file
        .live_buffer_events
        .map(|capacity| {
            NonZeroUsize::new(capacity).ok_or(MobHostStartupError::ResourceBoundZero {
                field: "live_buffer_events",
            })
        })
        .transpose()?;
    let pairing_password = resolve_mob_host_pairing_password(args, file, |name| {
        let value = std::env::var_os(name).ok_or_else(|| "variable is not set".to_string())?;
        value
            .into_string()
            .map_err(|_| "value is not valid Unicode".to_string())
    })?;
    Ok(ResolvedMobHostComposition {
        listen_tcp,
        advertise_tcp,
        live_ws,
        live_ws_advertise,
        identity_dir: args
            .identity_dir
            .clone()
            .or_else(|| file.identity_dir.clone())
            .unwrap_or_else(|| state_root.join("host-identity")),
        descriptor_out: args
            .descriptor_out
            .clone()
            .or_else(|| file.descriptor_out.clone())
            .unwrap_or_else(|| PathBuf::from("host-binding.json")),
        max_connections: file.max_connections,
        read_deadline: file.read_deadline_ms.map(Duration::from_millis),
        pairing_rate: file.pairing_rate,
        live_buffer_events,
        pairing_password,
    })
}

/// Resolve the runtime-only host pairing secret without ever rendering its
/// value into diagnostics. Explicit CLI sources override the programmatic
/// config slot; serialized realm config cannot populate that slot because it
/// remains `#[serde(skip)]`.
fn resolve_mob_host_pairing_password(
    args: &MobHostArgs,
    file: &MobHostConfig,
    env_lookup: impl FnOnce(&str) -> Result<String, String>,
) -> Result<Option<String>, MobHostStartupError> {
    let supplied = usize::from(args.pairing_password.is_some())
        + usize::from(args.pairing_password_env.is_some())
        + usize::from(args.pairing_password_file.is_some());
    if supplied > 1 {
        return Err(MobHostStartupError::PairingPasswordSourceConflict);
    }
    let password = if let Some(password) = args.pairing_password.clone() {
        Some(password)
    } else if let Some(name) = args.pairing_password_env.as_deref() {
        Some(
            env_lookup(name).map_err(|detail| MobHostStartupError::PairingPasswordEnv {
                name: name.to_string(),
                detail,
            })?,
        )
    } else if let Some(path) = args.pairing_password_file.as_ref() {
        Some(
            std::fs::read_to_string(path)
                .map(|value| value.trim_end_matches(['\r', '\n']).to_string())
                .map_err(|error| MobHostStartupError::PairingPasswordFile {
                    path: path.clone(),
                    detail: error.to_string(),
                })?,
        )
    } else {
        file.pairing_password.clone()
    };
    if let Some(password) = password.as_deref() {
        meerkat_comms::validate_pairing_secret(password).map_err(|error| {
            MobHostStartupError::PairingPasswordInvalid {
                detail: error.to_string(),
            }
        })?;
    }
    Ok(password)
}

fn ensure_pairing_listener_is_loopback(
    listen_addr: std::net::SocketAddr,
    pairing_enabled: bool,
) -> Result<(), MobHostStartupError> {
    if pairing_enabled && !listen_addr.ip().is_loopback() {
        return Err(MobHostStartupError::PairingRequiresLoopback { addr: listen_addr });
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tier-1 provider presence probe (R7, gotcha 13 — presence only, no network)
// ---------------------------------------------------------------------------

/// Presence-level provider resolvability probe over the daemon's
/// chain-composed effective config + the factory's token store.
///
/// Lives at the composition locus (the CLI names both `AgentFactory` and the
/// mob-side probe trait; the facade cannot name meerkat-mob types — the
/// dependency edge runs mob→facade).
pub(crate) struct FactoryProviderPresenceProbe {
    factory: AgentFactory,
    config: Config,
    realm: Option<RealmId>,
    token_store: Option<Arc<dyn meerkat_core::auth::TokenStore>>,
}

impl FactoryProviderPresenceProbe {
    /// Build the probe. A faulted token store is a typed startup error —
    /// provider presence with a broken credential backend fails closed.
    pub(crate) fn new(
        factory: &AgentFactory,
        config: Config,
        realm: Option<RealmId>,
    ) -> Result<Self, MobHostStartupError> {
        let token_store = factory.resolution_token_store().map_err(|err| {
            MobHostStartupError::CredentialBackend {
                detail: err.to_string(),
            }
        })?;
        Ok(Self {
            factory: factory.clone(),
            config,
            realm,
            token_store,
        })
    }
}

#[async_trait]
impl ProviderPresenceProbe for FactoryProviderPresenceProbe {
    async fn resolvable_providers(&self) -> Result<Vec<Provider>, ProviderPresenceProbeError> {
        probe_resolvable_providers_with_lookup(
            &self.config,
            self.realm.as_ref(),
            self.token_store.as_ref(),
            &|key| std::env::var(key).ok(),
        )
        .await
    }
}

#[async_trait]
impl MaterializePreflightProbe for FactoryProviderPresenceProbe {
    async fn preflight_llm_identity(
        &self,
        identity: &meerkat_core::SessionLlmIdentity,
        resume_prior: Option<&meerkat_core::SessionLlmIdentity>,
        custom_models: &std::collections::BTreeMap<String, meerkat_core::config::CustomModelConfig>,
        preferred_realm: Option<&RealmId>,
        auth_lease_handle: &meerkat_core::handles::GeneratedAuthLeaseHandle,
    ) -> Result<MaterializeLlmPreflightOutcome, ProviderPresenceProbeError> {
        Ok(
            match self
                .factory
                .preflight_resumed_llm_identity(
                    &self.config,
                    identity,
                    resume_prior,
                    custom_models,
                    preferred_realm,
                    Some(auth_lease_handle.clone()),
                )
                .await
            {
                Ok(()) => MaterializeLlmPreflightOutcome::Resolved,
                Err(error @ LlmIdentityPreflightError::ModelUnresolvable { .. }) => {
                    tracing::warn!(detail = %error, "member materialization model preflight rejected locally");
                    MaterializeLlmPreflightOutcome::ModelUnresolvable
                }
                Err(
                    error @ (LlmIdentityPreflightError::BindingUnresolvable { .. }
                    | LlmIdentityPreflightError::BindingSelection { .. }),
                ) => {
                    // The diagnostic may contain command stderr or backend
                    // detail. Keep it local; the bridge carries only the stable
                    // typed rejection and a sanitized reason.
                    tracing::warn!(detail = %error, "member materialization credential preflight rejected locally");
                    MaterializeLlmPreflightOutcome::BindingUnresolvable
                }
            },
        )
    }
}

/// Tier-2 per-binding presence walk (the W2.5 recipe): `None` binding walks
/// the provider's default chain (env-default included); `Some(ref)` walks
/// the NAMED realm chain strictly. Presence-level reads only — zero network,
/// zero OAuth (gotcha 13). A binding that names no candidate chain is typed
/// absence (`Ok(false)`), never a probe fault.
#[cfg(test)]
async fn probe_binding_presence_with_lookup(
    config: &Config,
    provider: Provider,
    binding: Option<&meerkat_core::AuthBindingRef>,
    realm: Option<&RealmId>,
    token_store: Option<&Arc<dyn meerkat_core::auth::TokenStore>>,
    lookup: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<bool, ProviderPresenceProbeError> {
    let Ok(candidates) =
        resolve_auth_binding_candidates_for_provider(config, provider, binding, realm, true)
    else {
        return Ok(false);
    };
    for target in candidates {
        match &target.auth_profile.source {
            CredentialSourceSpec::InlineSecret { .. } => return Ok(true),
            CredentialSourceSpec::Env { env, fallback } => {
                if env_secret_present(lookup, env, fallback) {
                    return Ok(true);
                }
            }
            CredentialSourceSpec::ManagedStore => {
                if let Some(store) = token_store {
                    let key = meerkat_core::auth::TokenKey::from_auth_binding(&target.auth_binding);
                    match store
                        .load_for(&key, meerkat_core::auth::TokenStoreAccess::Status)
                        .await
                    {
                        Ok(Some(_)) => return Ok(true),
                        Ok(None) => {}
                        Err(err) => {
                            return Err(ProviderPresenceProbeError::CredentialBackend {
                                detail: err.to_string(),
                            });
                        }
                    }
                }
            }
            // External resolvers, credential commands, and platform defaults
            // require invocation — a presence probe declines them.
            _ => {}
        }
    }
    Ok(false)
}

/// One env var (primary + ordered fallbacks) is "present" when either its
/// `RKAT_`-prefixed override or the var itself is set — mirroring
/// `resolve_simple_secret`'s canonical precedence, presence-only.
fn env_secret_present(
    lookup: &(dyn Fn(&str) -> Option<String> + Sync),
    var: &str,
    fallback: &[String],
) -> bool {
    std::iter::once(var)
        .chain(fallback.iter().map(String::as_str))
        .any(|candidate| {
            let rkat_override = if candidate.starts_with("RKAT_") {
                None
            } else {
                lookup(&format!("RKAT_{candidate}"))
            };
            rkat_override.or_else(|| lookup(candidate)).is_some()
        })
}

/// Tier-1 presence probe: pure config candidate walk
/// (`resolve_auth_binding_candidates_for_provider`, no I/O) + presence-level
/// reads only (env key presence; token-store row presence). Explicitly NOT
/// called: `ProviderRuntimeRegistry::resolve`, OAuth refresh, any provider
/// endpoint, external resolvers, credential commands, cloud metadata.
async fn probe_resolvable_providers_with_lookup(
    config: &Config,
    realm: Option<&RealmId>,
    token_store: Option<&Arc<dyn meerkat_core::auth::TokenStore>>,
    lookup: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<Vec<Provider>, ProviderPresenceProbeError> {
    let mut resolvable = Vec::new();
    for provider in Provider::ALL_CONCRETE {
        let Ok(candidates) =
            resolve_auth_binding_candidates_for_provider(config, *provider, None, realm, true)
        else {
            // No candidate chain for this provider — typed absence, not a
            // probe fault.
            continue;
        };
        let mut present = false;
        for target in candidates {
            match &target.auth_profile.source {
                CredentialSourceSpec::InlineSecret { .. } => {
                    present = true;
                }
                CredentialSourceSpec::Env { env, fallback } => {
                    if env_secret_present(lookup, env, fallback) {
                        present = true;
                    }
                }
                CredentialSourceSpec::ManagedStore => {
                    if let Some(store) = token_store {
                        let key =
                            meerkat_core::auth::TokenKey::from_auth_binding(&target.auth_binding);
                        match store
                            .load_for(&key, meerkat_core::auth::TokenStoreAccess::Status)
                            .await
                        {
                            Ok(Some(_)) => present = true,
                            Ok(None) => {}
                            Err(err) => {
                                return Err(ProviderPresenceProbeError::CredentialBackend {
                                    detail: err.to_string(),
                                });
                            }
                        }
                    }
                }
                // External resolvers, credential commands, and platform
                // defaults require invocation — a tier-1 presence probe
                // declines them (gotcha 13).
                _ => {}
            }
            if present {
                break;
            }
        }
        if present {
            resolvable.push(*provider);
        }
    }
    Ok(resolvable)
}

// ---------------------------------------------------------------------------
// Descriptor file sink (§7.2 step 1, §20.3 — 0600, typed contract)
// ---------------------------------------------------------------------------

pub(crate) struct DescriptorFileSink {
    path: PathBuf,
}

impl DescriptorFileSink {
    pub(crate) fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl HostDescriptorSink for DescriptorFileSink {
    fn publish(&self, descriptor_json: &str) -> Result<(), String> {
        write_descriptor_0600(&self.path, descriptor_json).map_err(|err| {
            format!(
                "failed to write host binding descriptor to {}: {err}",
                self.path.display()
            )
        })
    }
}

/// Write the descriptor with owner-only permissions. Unlike the member
/// `--comms-binding-out` precedent this is 0600 and carries the TYPED
/// `WireHostBindingDescriptor` (serialized by the actor), never ad-hoc JSON.
fn write_descriptor_0600(path: &std::path::Path, descriptor_json: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    if parent != std::path::Path::new(".") {
        std::fs::create_dir_all(parent)?;
    }
    let file_name = path.file_name().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "descriptor path has no file name",
        )
    })?;
    let temp_path = parent.join(format!(
        ".{}.{}.tmp",
        file_name.to_string_lossy(),
        uuid::Uuid::new_v4().simple()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let result = (|| {
        let mut file = options.open(&temp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(descriptor_json.as_bytes())?;
        file.flush()?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp_path, path)?;
        // The rename is the visibility commit. Directory sync is best-effort:
        // after commit the sink must return Ok rather than report an error
        // that falsely promises the new descriptor was never exposed.
        if let Ok(directory) = std::fs::File::open(parent) {
            let _ = directory.sync_all();
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

// ---------------------------------------------------------------------------
// The daemon
// ---------------------------------------------------------------------------

/// R2: the daemon's realm must be durable/rediscoverable. `--isolated`
/// resolves to a generated throwaway realm — typed reject BEFORE any side
/// effect (first statement of [`run_mob_host`]).
fn ensure_durable_realm(origin_hint: RealmOrigin) -> Result<(), MobHostStartupError> {
    if origin_hint == RealmOrigin::Generated {
        return Err(MobHostStartupError::IsolatedRealmUnsupported);
    }
    Ok(())
}

/// The schedule tools the member host hands its resident members, over the
/// realm's schedule service, with the host's judge of their writes attached
/// to that service: a resident member schedules for itself only
/// ([`HostResidentScheduleWriteJudge`]).
struct MemberHostScheduleTools {
    tools: Arc<dyn meerkat_core::AgentToolDispatcher>,
    judge: Arc<HostResidentScheduleWriteJudge>,
}

impl MemberHostScheduleTools {
    /// The tools over `schedule_service`, composed before the host actor
    /// exists: the session service that hands them to members is built
    /// first. The judge is attached here, unbound, so no session's write is
    /// taken before the residents are known.
    fn over(schedule_service: &meerkat::ScheduleService) -> Self {
        let judge = Arc::new(HostResidentScheduleWriteJudge::unbound());
        schedule_service.attach_write_judge(judge.clone());
        Self {
            tools: Arc::new(ScheduleToolDispatcher::new(schedule_service.clone())),
            judge,
        }
    }

    /// The tools, for the session service's default.
    fn tools(&self) -> Arc<dyn meerkat_core::AgentToolDispatcher> {
        Arc::clone(&self.tools)
    }

    /// The host actor's projection of who is resident, published once the
    /// actor exists: the judge reads it from then on.
    fn residents_published(&self, residents: watch::Receiver<HostObservationProjection>) {
        self.judge.bind_residents(residents);
    }
}

pub(crate) async fn run_mob_host(args: MobHostArgs, scope: &RuntimeScope) -> anyhow::Result<()> {
    ensure_durable_realm(scope.origin_hint)?;

    // 2. Chain-composed effective config; honor `[mob_host].realm` when no
    //    explicit realm was selected (flags > file > workspace derivation).
    let (config, realm_root) = crate::load_config(scope).await?;
    let mut scope = scope.clone();
    let mut config = config;
    let mut realm_root = realm_root;
    if let Some(file_realm) = config.mob_host.realm.clone()
        && scope.origin_hint == RealmOrigin::Workspace
        && file_realm != scope.locator.realm.as_str()
    {
        // Re-resolve the config-file realm with the same dual-root probing
        // as the primary scope: an explicit --state-root stays pinned; a
        // defaulted root lets the overridden realm be found where it already
        // exists instead of assuming the workspace realm's root.
        let pinned_root = (scope.root_choice == meerkat_core::RealmRootChoice::Explicit)
            .then(|| scope.locator.state_root.clone());
        let realm_cfg = RealmConfig {
            selection: RealmSelection::Explicit {
                realm_id: file_realm.clone(),
            },
            instance_id: scope.instance_id.clone(),
            backend_hint: None,
            state_root: pinned_root.clone(),
        };
        // Same layout-authority resolution as the primary scope: the
        // project-root walk (not the raw invocation context) feeds the
        // project-local candidate, and first-start materialization runs the
        // cross-candidate reservation instead of unlocked probes.
        let resolved = meerkat_core::StorageLayout::resolve(
            meerkat_core::StorageLayoutInputs {
                invocation_context: scope.context_root.clone().unwrap_or_else(|| {
                    std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."))
                }),
                explicit_state_root: pinned_root.clone(),
                user_config_root: scope.user_config_root.clone(),
                default_root: Some(meerkat_core::RealmRootDefault::ProjectLocal),
                probe_local_candidate: true,
            },
            &realm_cfg,
        )?;
        scope.locator = resolved.locator;
        scope.root_choice = resolved.root_choice;
        scope.layout = resolved.layout;
        scope.origin_hint = RealmOrigin::Explicit;
        let (reloaded_config, reloaded_root) = crate::load_config(&scope).await?;
        config = reloaded_config;
        realm_root = reloaded_root;
    }
    let realm_id = scope.locator.realm.clone();
    let composition =
        resolve_mob_host_composition(&args, &config.mob_host, &scope.locator.state_root)?;

    // 3. DL7: TcpBindPolicy on BOTH binds BEFORE anything opens a socket.
    let policy = if args.allow_remote {
        TcpBindPolicy::allow_remote()
    } else {
        TcpBindPolicy::local_only()
    };
    validate_tcp_bind_policy("mob-host", &composition.listen_tcp, policy)
        .map_err(MobHostStartupError::TcpBindPolicy)?;
    let listen_addr: std::net::SocketAddr = composition.listen_tcp.parse().map_err(|err| {
        anyhow::anyhow!(
            "invalid mob host listen_tcp '{}': {err}",
            composition.listen_tcp
        )
    })?;
    ensure_pairing_listener_is_loopback(listen_addr, composition.pairing_password.is_some())?;
    if let Some(live_ws) = composition.live_ws.as_deref() {
        validate_tcp_bind_policy("live-ws", live_ws, policy)
            .map_err(MobHostStartupError::TcpBindPolicy)?;
    }
    // Feature preflight: a configured live transport without the realtime
    // feature is a typed startup refusal, never a silently dead flag.
    #[cfg(not(feature = "openai-realtime"))]
    if composition.live_ws.is_some() {
        return Err(MobHostStartupError::LiveTransportUnavailable.into());
    }

    // 4. Realm lease: blocks destructive prune while the daemon lives.
    let lease = meerkat_store::start_realm_lease_in(
        &scope.locator.state_root,
        realm_id.as_str(),
        scope.instance_id.as_deref(),
        "rkat-mob-host",
    )
    .await?;

    // 5. Persistence + factory + runtime-backed session service + machine.
    let (manifest, persistence) = crate::create_persistence_bundle(&scope).await?;
    let durable_sessions = matches!(manifest.backend, RealmBackend::Sqlite);
    let store_path = crate::realm_store_path(&manifest, &scope);
    // Forked-participant authority is realm-scoped host substrate, not a
    // controller-local registry. It uses the same explicitly rooted custody
    // database as MobMcpState, never the realm directory or a mob event log.
    let capability_store: Arc<dyn meerkat_mob::store::ForkedParticipantStore> =
        Arc::new(meerkat_mob::store::SqliteForkedParticipantStore::open(
            meerkat_mob_mcp::MobMcpState::persistent_forked_participant_store_path(&realm_root),
        )?);
    let runtime_store = persistence.runtime_store();
    let session_store = persistence.session_store();
    let schedule_service = persistence.schedule_service();

    let project_root = scope
        .context_root
        .clone()
        .unwrap_or_else(|| realm_root.clone());
    let mut factory = AgentFactory::new(store_path)
        .session_store(session_store)
        .runtime_root(realm_root.clone())
        .project_root(project_root.clone())
        .builtins(true)
        .shell(true)
        .schedule(config.tools.schedule_enabled)
        .memory(true);
    if let Some(context_root) = scope.context_root.clone() {
        factory = factory.context_root(context_root);
    }
    if let Some(user_root) = scope.user_config_root.clone() {
        factory = factory.user_config_root(user_root);
    }
    let factory = crate::with_cli_confinement(factory, &config, &scope, &project_root)?;

    // Tier-1 probe material resolves BEFORE the factory moves into the
    // service builder (fail closed on a faulted credential backend).
    let probe = Arc::new(FactoryProviderPresenceProbe::new(
        &factory,
        config.clone(),
        Some(realm_id.clone()),
    )?);

    // Phase 6b (DEC-P6B-L9/L14): per-open realtime credential resolution
    // over the MEMBER HOST'S OWN realm chain (§16.5). The daemon exposes no
    // `config/set` surface, so the filesystem chain IS its entire config
    // truth: a `MemoryConfigStore` over the chain-loaded head config plus a
    // `FilesystemRealmConfigSource` over the state root re-read the chain
    // per open ("visible to the very next live/open" for file edits). Built
    // BEFORE `AgentFactory` moves into the service builder (the `probe`
    // pre-move pattern above).
    #[cfg(feature = "openai-realtime")]
    let live_session_factory: Option<
        Arc<dyn meerkat_client::realtime_session::RealtimeSessionFactory>,
    > = if composition.live_ws.is_some() {
        let live_config_store: Arc<dyn meerkat_core::ConfigStore> = Arc::new(
            meerkat_core::MemoryConfigStore::new(config.clone(), meerkat_models::canonical()),
        );
        let global_doc = Config::global_config_path()
            .unwrap_or_else(|| scope.locator.state_root.join("global").join("config.toml"));
        let realm_config_source: Arc<dyn meerkat_core::RealmConfigSource> =
            Arc::new(meerkat_store::FilesystemRealmConfigSource::new(
                scope.locator.state_root.clone(),
                global_doc,
                meerkat_models::canonical(),
            ));
        Some(
            meerkat::session_runtime::realtime_credentials::build_per_open_realtime_session_factory(
                &factory,
                live_config_store,
                realm_config_source,
                realm_id.clone(),
            ),
        )
    } else {
        None
    };

    // Whether this host's agents may write a schedule that creates a
    // session, from the host's own configuration.
    schedule_service.allow_agent_session_creation(config.tools.agent_schedules_may_create_sessions);
    let member_schedule_tools = MemberHostScheduleTools::over(&schedule_service);
    let default_schedule_tools = Some(member_schedule_tools.tools());
    // Workgraph is a CONTROLLING-host surface: remote members are
    // admission-denied for workgraph tools (plan A3; the phase-3 placement
    // gate), so the member-host daemon mounts no workgraph service and no
    // workgraph tool dispatcher.
    let (service, runtime_adapter) = crate::build_cli_runtime_backed_service_with_defaults(
        factory,
        config.clone(),
        persistence,
        meerkat_store::realm_paths_in(&scope.locator.state_root, scope.locator.realm.as_str())
            .root
            .join("config_state.json"),
        default_schedule_tools,
        None,
        Some(&scope),
    )?;
    let capability_source_runtime: Arc<dyn ForkedParticipantSourceRuntime> = service.clone();

    // 6. Live plane (DEC-P2-8, served since 6b): four facade roles over the
    //    daemon's session service; the live bridge responder arms serve the
    //    listener through the machine-injected `ServiceMemberLiveHost`, and
    //    the advertised URL is a real bind-ceremony fact.
    #[cfg(feature = "openai-realtime")]
    let live = if let Some(live_ws_addr) = composition.live_ws.as_deref() {
        let listener = tokio::net::TcpListener::bind(live_ws_addr).await?;
        let local_addr = listener.local_addr()?;
        let projection = Arc::new(meerkat::surface::ServiceLiveProjection::new(
            Arc::clone(&service),
            Arc::clone(&runtime_adapter),
        ));
        let projection_sink: Arc<dyn meerkat_live::LiveProjectionSink> = projection.clone();
        let close_feedback: Arc<dyn meerkat_live::LiveChannelCloseFeedback> = projection.clone();
        let status_feedback: Arc<dyn meerkat_live::LiveChannelStatusFeedback> = projection.clone();
        let token_authority: Arc<dyn meerkat_live::LiveWsTokenAuthority> = projection;
        let host = Arc::new(
            meerkat_live::LiveAdapterHost::new(projection_sink)
                .with_tool_timeout(meerkat_live::DEFAULT_LIVE_TOOL_TIMEOUT),
        );
        // DEC-P6B-L11 (§16.2 tool parity): live tool calls raised mid-turn
        // on a member-host channel dispatch into the owning session's
        // dispatcher through the canonical service seam.
        host.set_live_tool_dispatcher(Arc::new(meerkat::surface::ServiceLiveToolDispatcher::new(
            Arc::clone(&service),
        )));
        let ws_state = Arc::new(meerkat_live::LiveWsState::new(
            Arc::clone(&host),
            close_feedback,
            status_feedback,
            token_authority,
        ));
        let ws_state_task = Arc::clone(&ws_state);
        let handle = tokio::spawn(async move {
            meerkat_live::serve_live_ws_listener(listener, ws_state_task).await
        });
        // Phase 6b (ADJ-P6B-16): the live bridge responder arms serve this
        // listener through the ONE extracted pipeline. Install the
        // machine-injected member live host — bootstrap URLs mint against
        // the operator-declared advertise URL (DL6), tokens against the
        // owning session's machine, credentials per open over the daemon's
        // own realm chain. Not composed ⇒ not installed: the arms reply
        // typed `LiveTransportUnavailable` (the fail-closed backstop behind
        // the controlling host's `host_live_endpoints` gate).
        match (
            live_session_factory.as_ref(),
            composition.live_ws_advertise.as_deref(),
        ) {
            (Some(session_factory), Some(advertise)) => {
                runtime_adapter.set_member_live_host(Arc::new(
                    meerkat::surface::ServiceMemberLiveHost::new(
                        meerkat::surface::ServiceMemberLiveHostConfig {
                            service: Arc::clone(&service),
                            runtime_adapter: Arc::clone(&runtime_adapter),
                            host: Arc::clone(&host),
                            ws_state: Some(Arc::clone(&ws_state)),
                            base_url: Some(advertise.to_string()),
                            session_factory: Arc::clone(session_factory),
                            realm_id: Some(realm_id.clone()),
                            instance_id: scope.instance_id.clone(),
                            backend: Some(manifest.backend.as_str().to_string()),
                        },
                    ),
                ));
            }
            _ => {
                // `--live-ws` requires `--live-ws-advertise` and composes
                // the per-open factory above; reaching here means the live
                // plane is only partially composed — leave the slot empty
                // so the bridge arms degrade typed instead of minting
                // unreachable bootstraps.
                eprintln!(
                    "rkat mob host live-ws: live plane partially composed; \
                     member live bridge arms will reply live_transport_unavailable"
                );
            }
        }
        eprintln!(
            "rkat mob host live-ws listening on ws://{local_addr}{} (advertised: {})",
            meerkat_live::LIVE_WS_PATH,
            composition.live_ws_advertise.as_deref().unwrap_or_default(),
        );
        Some(AbortOnDropTask::new(handle))
    } else {
        None
    };
    let live_endpoint = composition
        .live_ws
        .is_some()
        .then(|| composition.live_ws_advertise.clone())
        .flatten();

    // 7. Host identity (§20.3): 0700 dir BEFORE key material lands (the key
    //    file itself is created 0600 by `Keypair::load_or_generate`, its
    //    secret buffer zeroized).
    tokio::fs::create_dir_all(&composition.identity_dir).await?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        tokio::fs::set_permissions(
            &composition.identity_dir,
            std::fs::Permissions::from_mode(0o700),
        )
        .await?;
    }
    let host_keypair =
        Arc::new(meerkat_comms::Keypair::load_or_generate(&composition.identity_dir).await?);

    // 8. Host comms runtime: host identity, machine-gated classification +
    //    peer request/response authority, NO listener of its own — ingress
    //    arrives through the acceptor demux.
    let participant_name = format!("rkat-mob-host/{}", realm_id.as_str());
    let host_comms = build_host_comms_runtime(
        &participant_name,
        meerkat_comms::Keypair::from_secret(host_keypair.secret_bytes()),
    )?;

    // 9. Host acceptor (D1): identity registry + pairing watch slot; the
    //     §21.2 pre-auth bounds come from `[mob_host]`.
    let registry = Arc::new(meerkat_comms::HostAcceptorIdentityRegistry::new());
    let (descriptor_watch_tx, descriptor_watch_rx) = watch::channel(String::new());
    let mut bounds = meerkat_comms::HostAcceptorBounds::default();
    if let Some(max_connections) = composition.max_connections {
        bounds.max_connections = max_connections;
    }
    if let Some(read_deadline) = composition.read_deadline {
        bounds.read_deadline = read_deadline;
    }
    if let Some(per_minute) = composition.pairing_rate {
        bounds.pairing_rate = meerkat_comms::PairingRateLimit {
            max_attempts: per_minute,
            window: Duration::from_mins(1),
        };
    }
    let pairing =
        composition
            .pairing_password
            .clone()
            .map(|password| meerkat_comms::HostPairingConfig {
                password,
                host_keypair: Arc::clone(&host_keypair),
                participant_name: participant_name.clone(),
                descriptor_json: descriptor_watch_rx,
            });
    let acceptor_config = meerkat_comms::HostAcceptorConfig {
        listen_tcp: listen_addr,
        advertise_address: composition.advertise_tcp.clone(),
        registry: Arc::clone(&registry),
        pairing,
        bounds,
    };

    // 10. The actor: recover-or-create authority state from the R8 rows,
    //     register the host identity on the demux, mint the one-time token,
    //     publish the 0600 descriptor, revive recorded members from their
    //     stored specs (A20 — zero bridge traffic), start the bridge
    //     responder. The member substrate (DEC-P3H-2) injects the SAME
    //     runtime-backed session service + MeerkatMachine the daemon
    //     composed above; `MaterializeMember`/`ReleaseMember` build against
    //     it through the one `build_agent_config` compiler.
    let member_identity_root =
        meerkat::canonical_session_comms_identity_root(scope.user_config_root.as_deref())
            .map_err(|detail| anyhow::anyhow!("mob host member identity root: {detail}"))?;
    let durable_log: Option<Arc<dyn meerkat_runtime::member_observation::DurableEventLogRead>> =
        durable_sessions.then(|| {
            Arc::new(ServiceDurableEventLogRead {
                service: Arc::clone(&service),
            }) as Arc<dyn meerkat_runtime::member_observation::DurableEventLogRead>
        });
    let (acceptor, actor) = spawn_member_host_ingress(
        acceptor_config,
        |advertised_address| MobHostActorConfig {
            host_runtime: Arc::clone(&host_comms.runtime),
            host_dsl: Arc::clone(&host_comms.dsl),
            host_inbox_sender: host_comms.inbox_sender.clone(),
            host_keypair: Arc::clone(&host_keypair),
            registry,
            persistence: Arc::new(RuntimeStoreHostBindingPersistence::new(runtime_store)),
            probe: Arc::clone(&probe) as Arc<dyn ProviderPresenceProbe>,
            capability_facts: HostCapabilityFacts {
                durable_sessions,
                memory_store: cfg!(feature = "memory-store"),
                mcp: cfg!(feature = "mcp"),
            },
            advertised_address,
            live_endpoint,
            descriptor_watch_tx,
            descriptor_sink: Arc::new(DescriptorFileSink::new(composition.descriptor_out.clone())),
            member_host: Some(HostMemberSubstrate {
                session_service: Arc::clone(&service) as Arc<dyn MobSessionService>,
                runtime_adapter: Arc::clone(&runtime_adapter),
                member_runtime_registration_hook: None,
                tool_consequence_policy_registry: None,
                durable_event_log: durable_log.clone(),
                realm_backend_persistent: durable_sessions,
                member_identity_root,
                preflight_probe: probe as Arc<dyn MaterializePreflightProbe>,
                forked_participant_realm: Some(realm_id.clone()),
                forked_participant_store: Some(capability_store),
                forked_participant_source_runtime: Some(capability_source_runtime),
            }),
            forked_participant_sweep_interval: None,
        },
        MobHostActorOptions::default().with_member_work_orders(args.member_work_orders),
        |actor| {
            // Publish residency to schedule tools before waiting on recovery.
            member_schedule_tools.residents_published(actor.observation_watch());
        },
    )
    .await?;
    let advertised_address = acceptor.advertised_address().to_string();
    // The ingress composition has waited for the host-owned A20 revival,
    // initial observation publish, maintenance and responder drain. The
    // schedule driver cannot claim a revived member ahead of its incarnation.

    // 11. Member observation substrate (§7.4 phase 6, DEC-P6E-2): the
    //      machine-wide injected host serving `ReadMemberHistory` /
    //      `PollMemberEvents` / directed-turn admission over the facade
    //      service's durable event log (None on Memory backends — the
    //      bounded ring substitutes) + the actor's observation projection.
    let mut observation = HostMemberObservation::new(
        actor.runtime_incarnation(),
        Arc::clone(&service) as Arc<dyn MobSessionService>,
        durable_log,
        actor.observation_watch(),
        actor.observation_pending_sender(),
        actor.observation_ack_sender(),
    );
    if let Some(capacity) = composition.live_buffer_events {
        observation = observation.with_event_ring_capacity(capacity);
    }
    let observation = Arc::new(observation);
    runtime_adapter.set_member_observation_host(observation.clone());
    let member_observation_recovery = observation.recover_pending_turns().await;

    // 12. Schedule host (§18.5): realm-local stores, REAL session-target
    //     delivery, actor-projected `mob_member:` identity resolution, and no
    //     runnable registry. Ordinary mob-target schedules remain controller-
    //     host-only and fail typed at fire. It starts only after host-owned
    //     member revival and observation recovery, so it can never install
    //     generic runtime plumbing ahead of an exact member incarnation. No
    //     workgraph service: attention overlays are controlling-host facts
    //     (plan A3).
    let schedule_mob_host: Arc<dyn SurfaceScheduleMobHost> =
        Arc::new(HostObservationScheduleMobHost::new(
            actor.observation_watch(),
            "scheduled mob targets are not supported by a remote member host",
        ));
    let schedule_host = spawn_runtime_backed_schedule_host_with_mobs(
        Arc::clone(&service),
        Arc::clone(&runtime_adapter),
        config,
        schedule_service,
        SessionBuildOptions::default(),
        schedule_mob_host,
        None,
        None,
        format!("rkat-mob-host:{}", realm_id.as_str()),
    );

    eprintln!(
        "rkat mob host serving realm '{}' on {} (descriptor: {})",
        realm_id.as_str(),
        advertised_address,
        composition.descriptor_out.display()
    );

    // 13. Run until SIGINT/SIGTERM; shutdown in reverse composition order.
    shutdown_signal::wait_for_shutdown_signal().await?;
    eprintln!("rkat mob host shutting down");
    acceptor.shutdown().await;
    if let Some(schedule_host) = schedule_host {
        schedule_host.shutdown().await;
    }
    if let Some(owner) = member_observation_recovery {
        owner.shutdown().await;
    }
    actor.shutdown().await;
    #[cfg(feature = "openai-realtime")]
    if let Some(task) = live {
        task.abort_and_join().await;
    }
    lease.shutdown().await;
    Ok(())
}

/// Compose the member host's socket and authority owner over one address.
async fn spawn_member_host_ingress(
    acceptor_config: meerkat_comms::HostAcceptorConfig,
    actor_config: impl FnOnce(String) -> MobHostActorConfig,
    actor_options: MobHostActorOptions,
    actor_started: impl FnOnce(&meerkat_mob::runtime::host_actor::MobHostActorHandle),
) -> anyhow::Result<(
    meerkat_comms::HostAcceptorHandle,
    meerkat_mob::runtime::host_actor::MobHostActorHandle,
)> {
    // Reserve the real address for descriptor publication, but do not listen
    // while registry recovery or member revival can leave an envelope unserved.
    // A peer then gets a definite refused dial and may retry its unsent request.
    let bound = meerkat_comms::bind_host_acceptor(acceptor_config)?;
    let mut actor = spawn_mob_host_actor_with_options(
        actor_config(bound.advertised_address().to_string()),
        actor_options,
    )
    .await?;
    actor_started(&actor);
    if let Err(error) = actor.wait_for_initial_revival().await {
        actor.shutdown().await;
        return Err(error.into());
    }
    let acceptor = match bound.start() {
        Ok(acceptor) => acceptor,
        Err(error) => {
            actor.shutdown().await;
            return Err(error.into());
        }
    };
    Ok((acceptor, actor))
}

/// Durable event-log read adapter over the daemon's concrete facade service
/// (DEC-P6E-2): hands `HostMemberObservation` the
/// `event_log_read_from`/`event_log_latest_seq` reads without widening
/// `MobSessionService`.
struct ServiceDurableEventLogRead {
    service: Arc<PersistentSessionService<FactoryAgentBuilder>>,
}

#[async_trait]
impl meerkat_runtime::member_observation::DurableEventLogRead for ServiceDurableEventLogRead {
    async fn read_from(
        &self,
        session: &meerkat_core::types::SessionId,
        from_seq: u64,
        max_rows: usize,
    ) -> Result<
        Option<
            Vec<(
                u64,
                meerkat_core::event::EventEnvelope<meerkat_core::event::AgentEvent>,
            )>,
        >,
        meerkat_runtime::member_observation::MemberObservationError,
    > {
        match self
            .service
            .event_log_read_from_bounded(session, from_seq, max_rows)
            .await
        {
            Ok(Some(rows)) => Ok(Some(
                rows.into_iter()
                    .map(|row| (row.seq, row.to_envelope()))
                    .collect(),
            )),
            Ok(None) => Ok(None),
            // Projection halt / store fault: serve typed-unavailable, never
            // a laundered empty page (the log has a hole from the halt).
            Err(error) => Err(
                meerkat_runtime::member_observation::MemberObservationError::Unavailable {
                    reason: error.to_string(),
                },
            ),
        }
    }

    async fn latest_seq(
        &self,
        session: &meerkat_core::types::SessionId,
    ) -> Result<Option<u64>, meerkat_runtime::member_observation::MemberObservationError> {
        self.service
            .event_log_latest_seq(session)
            .await
            .map_err(|error| {
                meerkat_runtime::member_observation::MemberObservationError::Unavailable {
                    reason: error.to_string(),
                }
            })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use meerkat_core::agent::CommsRuntime as _;
    use meerkat_mob::runtime::host_actor::{
        HostBindingDeletionAuthority, HostBindingPersistenceAuthority,
        MemberRowPersistenceAuthority, MobHostActorError, MobHostBindingPersistence,
        MobHostBindingRecord, MobHostRevocationReceipt,
    };
    use meerkat_runtime::RuntimeStore as _;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct StartupPersistence {
        inner: RuntimeStoreHostBindingPersistence,
        store: Arc<meerkat_runtime::SqliteRuntimeStore>,
        _state: tempfile::TempDir,
        held_read: usize,
        fail_after_hold: bool,
        reads: AtomicUsize,
        revokes: AtomicUsize,
        entered: tokio::sync::Notify,
        release: tokio::sync::Semaphore,
    }

    impl StartupPersistence {
        fn new(held_read: usize) -> Self {
            let state = tempfile::tempdir().expect("host startup state");
            let store = Arc::new(
                meerkat_runtime::SqliteRuntimeStore::new(state.path().join("host.sqlite3"))
                    .expect("host binding store"),
            );
            Self {
                inner: RuntimeStoreHostBindingPersistence::new(store.clone()),
                store,
                _state: state,
                held_read,
                fail_after_hold: false,
                reads: AtomicUsize::new(0),
                revokes: AtomicUsize::new(0),
                entered: tokio::sync::Notify::new(),
                release: tokio::sync::Semaphore::new(0),
            }
        }

        async fn seed_binding(&self, mob_id: &str, sender: &meerkat_comms::Keypair) {
            let record = MobHostBindingRecord {
                supervisor_peer_id: sender.public_key().to_peer_id().to_string(),
                supervisor_signing_key: *sender.public_key().as_bytes(),
                epoch: 1,
                binding_generation: 1,
                accepted_capabilities: None,
                materialized: Default::default(),
                released: Default::default(),
                turn_outcomes: Default::default(),
                turn_outcome_acknowledged: Default::default(),
                tracked_input_cancellations: Default::default(),
                turn_outcome_pending: Default::default(),
                forked_participant_obligations: Default::default(),
            };
            assert!(
                self.store
                    .put_mob_host_binding_if_absent(
                        mob_id,
                        &serde_json::to_vec(&record).expect("binding bytes")
                    )
                    .await
                    .expect("seed exact recovered binding")
            );
        }
    }

    #[async_trait]
    impl MobHostBindingPersistence for StartupPersistence {
        async fn list_records(
            &self,
        ) -> Result<Vec<(String, MobHostBindingRecord)>, MobHostActorError> {
            if self.reads.fetch_add(1, Ordering::SeqCst) + 1 == self.held_read {
                self.entered.notify_one();
                self.release
                    .acquire()
                    .await
                    .expect("startup gate open")
                    .forget();
                assert!(!self.fail_after_hold, "injected post-commit actor exit");
            }
            self.inner.list_records().await
        }

        async fn load(
            &self,
            mob_id: &str,
        ) -> Result<Option<MobHostBindingRecord>, MobHostActorError> {
            self.inner.load(mob_id).await
        }

        async fn list_revocations(
            &self,
        ) -> Result<Vec<(String, MobHostRevocationReceipt)>, MobHostActorError> {
            self.inner.list_revocations().await
        }

        async fn load_revocation(
            &self,
            mob_id: &str,
        ) -> Result<Option<MobHostRevocationReceipt>, MobHostActorError> {
            self.inner.load_revocation(mob_id).await
        }

        async fn put_if_absent(
            &self,
            mob_id: &str,
            record: &MobHostBindingRecord,
            authority: &HostBindingPersistenceAuthority,
        ) -> Result<bool, MobHostActorError> {
            self.inner.put_if_absent(mob_id, record, authority).await
        }

        async fn compare_and_put(
            &self,
            mob_id: &str,
            expected: &MobHostBindingRecord,
            next: &MobHostBindingRecord,
            authority: &HostBindingPersistenceAuthority,
        ) -> Result<bool, MobHostActorError> {
            self.inner
                .compare_and_put(mob_id, expected, next, authority)
                .await
        }

        async fn compare_and_put_member_rows(
            &self,
            mob_id: &str,
            expected: &MobHostBindingRecord,
            next: &MobHostBindingRecord,
            authority: &MemberRowPersistenceAuthority,
        ) -> Result<bool, MobHostActorError> {
            self.inner
                .compare_and_put_member_rows(mob_id, expected, next, authority)
                .await
        }

        async fn revoke(
            &self,
            mob_id: &str,
            expected: &MobHostBindingRecord,
            receipt: &MobHostRevocationReceipt,
            authority: &HostBindingDeletionAuthority,
        ) -> Result<bool, MobHostActorError> {
            self.revokes.fetch_add(1, Ordering::SeqCst);
            self.inner
                .revoke(mob_id, expected, receipt, authority)
                .await
        }
    }

    struct StartupCapabilities {
        inner: meerkat_mob::store::SqliteForkedParticipantStore,
        reads: AtomicUsize,
        entered: tokio::sync::Notify,
        release: tokio::sync::Semaphore,
    }

    #[async_trait]
    impl meerkat_mob::store::ForkedParticipantStore for StartupCapabilities {
        async fn insert_reserved(
            &self,
            record: &meerkat_mob::store::ForkedParticipantRecord,
        ) -> Result<meerkat_mob::store::ForkedParticipantRecord, meerkat_mob::store::MobStoreError>
        {
            self.inner.insert_reserved(record).await
        }
        async fn load_by_capability_id(
            &self,
            id: &meerkat_mob::forked_participant::ForkedParticipantCapabilityId,
        ) -> Result<
            Option<meerkat_mob::store::ForkedParticipantRecord>,
            meerkat_mob::store::MobStoreError,
        > {
            self.inner.load_by_capability_id(id).await
        }
        async fn load_by_request_id(
            &self,
            id: &meerkat_mob::forked_participant::ForkedParticipantRequestId,
        ) -> Result<
            Option<meerkat_mob::store::ForkedParticipantRecord>,
            meerkat_mob::store::MobStoreError,
        > {
            self.inner.load_by_request_id(id).await
        }
        async fn load_by_fork_session_id(
            &self,
            id: &meerkat_core::SessionId,
        ) -> Result<
            Option<meerkat_mob::store::ForkedParticipantRecord>,
            meerkat_mob::store::MobStoreError,
        > {
            self.inner.load_by_fork_session_id(id).await
        }
        async fn load_exact(
            &self,
            reference: &meerkat_mob::forked_participant::ForkedParticipantRef,
        ) -> Result<meerkat_mob::store::ForkedParticipantRecord, meerkat_mob::store::MobStoreError>
        {
            self.inner.load_exact(reference).await
        }
        async fn commit(
            &self,
            record: &meerkat_mob::store::ForkedParticipantRecord,
        ) -> Result<meerkat_mob::store::ForkedParticipantRecord, meerkat_mob::store::MobStoreError>
        {
            self.inner.commit(record).await
        }
        async fn list_all(
            &self,
        ) -> Result<
            Vec<meerkat_mob::store::ForkedParticipantRecord>,
            meerkat_mob::store::MobStoreError,
        > {
            if self.reads.fetch_add(1, Ordering::SeqCst) == 0 {
                self.entered.notify_one();
                self.release
                    .acquire()
                    .await
                    .expect("initial sweep gate open")
                    .forget();
            }
            self.inner.list_all().await
        }
    }

    fn initial_sweep_substrate(
        persistence: &StartupPersistence,
    ) -> (HostMemberSubstrate, Arc<StartupCapabilities>) {
        let root = persistence._state.path();
        let stores = meerkat_mob::SqliteMobStores::open(root.join("capabilities.sqlite3"))
            .expect("real capability store");
        let capabilities = Arc::new(StartupCapabilities {
            inner: stores.forked_participant_store(),
            reads: AtomicUsize::new(0),
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Semaphore::new(0),
        });
        let sessions: Arc<dyn meerkat::SessionStore> = Arc::new(
            meerkat::SqliteSessionStore::open(root.join("sessions.sqlite3"))
                .expect("session store"),
        );
        let bundle = meerkat::PersistenceBundle::new(
            sessions.clone(),
            persistence.store.clone(),
            Arc::new(meerkat_store::MemoryBlobStore::default()),
        )
        .expect("runtime persistence");
        let factory = AgentFactory::new(root.join("sessions"))
            .session_store(sessions)
            .builtins(false)
            .shell(false);
        let (service, runtime_adapter) = crate::build_cli_runtime_backed_service_with_defaults(
            factory,
            Config::default(),
            bundle,
            root.join("config_state.json"),
            None,
            None,
            None,
        )
        .expect("real CLI session service");
        let substrate = HostMemberSubstrate {
            session_service: service.clone(),
            runtime_adapter,
            member_runtime_registration_hook: None,
            tool_consequence_policy_registry: None,
            durable_event_log: None,
            realm_backend_persistent: true,
            member_identity_root: root.join("identities"),
            preflight_probe: Arc::new(StartupProbe),
            forked_participant_realm: Some(RealmId::parse("global").expect("capability realm")),
            forked_participant_store: Some(capabilities.clone()),
            forked_participant_source_runtime: Some(service),
        };
        (substrate, capabilities)
    }

    struct StartupProbe;

    #[async_trait]
    impl ProviderPresenceProbe for StartupProbe {
        async fn resolvable_providers(&self) -> Result<Vec<Provider>, ProviderPresenceProbeError> {
            Ok(Vec::new())
        }
    }

    #[async_trait]
    impl MaterializePreflightProbe for StartupProbe {
        async fn preflight_llm_identity(
            &self,
            _identity: &meerkat_core::SessionLlmIdentity,
            _resume_prior: Option<&meerkat_core::SessionLlmIdentity>,
            _custom_models: &std::collections::BTreeMap<
                String,
                meerkat_core::config::CustomModelConfig,
            >,
            _preferred_realm: Option<&meerkat_core::RealmId>,
            _auth_lease_handle: &meerkat_core::handles::GeneratedAuthLeaseHandle,
        ) -> Result<
            meerkat_mob::runtime::host_materialize::MaterializeLlmPreflightOutcome,
            ProviderPresenceProbeError,
        > {
            Ok(meerkat_mob::runtime::host_materialize::MaterializeLlmPreflightOutcome::ModelUnresolvable)
        }
    }

    struct StartupDescriptorSink;

    impl HostDescriptorSink for StartupDescriptorSink {
        fn publish(&self, _descriptor_json: &str) -> Result<(), String> {
            Ok(())
        }
    }

    type StartedIngress = (
        meerkat_comms::HostAcceptorHandle,
        meerkat_mob::runtime::host_actor::MobHostActorHandle,
    );

    fn start_held_member_host(
        persistence: Arc<StartupPersistence>,
    ) -> (
        Arc<meerkat_comms::CommsRuntime>,
        tokio::sync::oneshot::Receiver<String>,
        tokio::task::JoinHandle<anyhow::Result<StartedIngress>>,
    ) {
        start_held_member_host_with_substrate(persistence, None)
    }

    fn start_held_member_host_with_substrate(
        persistence: Arc<StartupPersistence>,
        member_host: Option<HostMemberSubstrate>,
    ) -> (
        Arc<meerkat_comms::CommsRuntime>,
        tokio::sync::oneshot::Receiver<String>,
        tokio::task::JoinHandle<anyhow::Result<StartedIngress>>,
    ) {
        let keypair = Arc::new(meerkat_comms::Keypair::generate());
        let host = build_host_comms_runtime(
            &format!("startup-window-{}", uuid::Uuid::new_v4()),
            meerkat_comms::Keypair::from_secret(keypair.secret_bytes()),
        )
        .expect("host runtime builds");
        let registry = Arc::new(meerkat_comms::HostAcceptorIdentityRegistry::new());
        let config = meerkat_comms::HostAcceptorConfig {
            listen_tcp: "127.0.0.1:0".parse().expect("loopback address"),
            advertise_address: None,
            registry: Arc::clone(&registry),
            pairing: None,
            bounds: meerkat_comms::HostAcceptorBounds::default(),
        };
        let (address_tx, address_rx) = tokio::sync::oneshot::channel();
        let (descriptor_watch_tx, _descriptor_watch_rx) = watch::channel(String::new());
        let runtime = Arc::clone(&host.runtime);
        let startup = tokio::spawn(async move {
            spawn_member_host_ingress(
                config,
                |advertised_address| {
                    address_tx
                        .send(advertised_address.clone())
                        .expect("address reader lives");
                    MobHostActorConfig {
                        host_runtime: host.runtime,
                        host_dsl: host.dsl,
                        host_inbox_sender: host.inbox_sender,
                        host_keypair: keypair,
                        registry,
                        persistence,
                        probe: Arc::new(StartupProbe),
                        capability_facts: HostCapabilityFacts {
                            durable_sessions: false,
                            memory_store: false,
                            mcp: false,
                        },
                        advertised_address,
                        live_endpoint: None,
                        descriptor_watch_tx,
                        descriptor_sink: Arc::new(StartupDescriptorSink),
                        member_host,
                        forked_participant_sweep_interval: None,
                    }
                },
                MobHostActorOptions::default(),
                |_| {},
            )
            .await
        });
        (runtime, address_rx, startup)
    }

    fn startup_envelope(
        recipient: meerkat_comms::PubKey,
        sender: &meerkat_comms::Keypair,
        params: serde_json::Value,
        reply_endpoint: Option<meerkat_core::comms::PeerAddress>,
    ) -> meerkat_comms::Envelope {
        let mut envelope = meerkat_comms::Envelope {
            id: uuid::Uuid::new_v4(),
            from: sender.public_key(),
            to: recipient,
            kind: meerkat_comms::MessageKind::Request {
                intent: meerkat_core::comms::SUPERVISOR_BRIDGE_INTENT.to_string(),
                params,
                blocks: None,
                reply_endpoint,
                content_taint: None,
                handling_mode: None,
                objective_id: None,
            },
            sig: meerkat_comms::Signature::new([0; 64]),
        };
        envelope.sign(sender);
        envelope
    }

    async fn startup_connection(
        address: &str,
    ) -> Result<meerkat_comms::transport::tcp::TcpConnection, meerkat_comms::TransportError> {
        meerkat_comms::transport::tcp::TcpConnection::connect(
            address
                .strip_prefix("tcp://")
                .expect("TCP route")
                .parse()
                .expect("socket address"),
        )
        .await
    }

    async fn assert_one_startup_ack(address: &str, envelope: &meerkat_comms::Envelope) {
        let mut connection = startup_connection(address)
            .await
            .expect("serving host accepts");
        connection
            .send(envelope)
            .await
            .expect("write one signed request");
        let ack = tokio::time::timeout(Duration::from_secs(5), connection.recv())
            .await
            .expect("ack deadline")
            .expect("one ack");
        assert!(ack.verify(), "ack is signed by the addressed host");
        assert_eq!(ack.from, envelope.to);
        assert_eq!(ack.to, envelope.from);
        assert!(
            matches!(ack.kind, meerkat_comms::MessageKind::Ack { in_reply_to } if in_reply_to == envelope.id)
        );
        assert!(
            tokio::time::timeout(Duration::from_secs(5), connection.recv())
                .await
                .expect("single-frame connection closes")
                .is_err(),
            "one envelope produces only one ack"
        );
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum StartupBoundary {
        BeforeIdentityCommit,
        PostCommitRecovery,
        InitialCapabilitySweep,
    }

    /// Gate real store calls: the first binding read precedes registry commit,
    /// the second is post-revival reconciliation, and the first capability
    /// list belongs to the initial maintenance pass. Each must finish before
    /// the responder's address begins accepting connections.
    async fn assert_startup_refuses_until_ready(boundary: StartupBoundary) {
        use meerkat_contracts::wire::supervisor_bridge::{
            BridgeCommand, BridgeHostRevokePayload, BridgePeerSpec, BridgeProtocolVersion,
        };
        let persistence = Arc::new(StartupPersistence::new(match boundary {
            StartupBoundary::BeforeIdentityCommit => 1,
            StartupBoundary::PostCommitRecovery => 2,
            StartupBoundary::InitialCapabilitySweep => 0,
        }));
        let (member_host, capabilities) = if boundary == StartupBoundary::InitialCapabilitySweep {
            let (substrate, capabilities) = initial_sweep_substrate(&persistence);
            (Some(substrate), Some(capabilities))
        } else {
            (None, None)
        };
        let sender = meerkat_comms::Keypair::generate();
        let mob_id = "startup-revoke";
        persistence.seed_binding(mob_id, &sender).await;
        // Reserve a callback address that definitively refuses connections;
        // reply routing must not introduce an unrelated waiting listener.
        let callback = tokio::net::TcpSocket::new_v4().expect("callback socket");
        callback
            .bind("127.0.0.1:0".parse().expect("callback bind address"))
            .expect("reserve callback address");
        let reply_address = format!("tcp://{}", callback.local_addr().expect("callback address"));
        let params = serde_json::to_value(BridgeCommand::RevokeHost(BridgeHostRevokePayload {
            supervisor: BridgePeerSpec {
                name: "startup-controller".to_string(),
                peer_id: sender.public_key().to_peer_id().to_string(),
                address: reply_address.clone(),
                pubkey: *sender.public_key().as_bytes(),
            },
            epoch: 1,
            binding_generation: 1,
            protocol_version: BridgeProtocolVersion::V4,
            mob_id: mob_id.to_string(),
        }))
        .expect("typed revoke command");
        let (runtime, address, startup) =
            start_held_member_host_with_substrate(Arc::clone(&persistence), member_host);
        let address = address.await.expect("bound address");
        let entered = capabilities
            .as_ref()
            .map_or(&persistence.entered, |capabilities| &capabilities.entered);
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .expect("real startup read is held");
        let envelope = startup_envelope(
            runtime.public_key(),
            &sender,
            params,
            Some(meerkat_core::comms::PeerAddress::parse(&reply_address).expect("callback route")),
        );
        let mut early = startup_connection(&address).await;
        let initially_refused = matches!(&early, Err(meerkat_comms::TransportError::Io(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused);
        let deadline = meerkat_comms::host_acceptor::DEFAULT_HOST_ACCEPTOR_READ_DEADLINE;
        if early.is_err() && boundary != StartupBoundary::BeforeIdentityCommit {
            // Check again while still held beyond the real connection bound:
            // an incorrectly early readiness signal may not have started
            // listening at the instant of the first dial.
            tokio::time::sleep(deadline + Duration::from_millis(50)).await;
            early = startup_connection(&address).await;
        }
        let refused = initially_refused
            && matches!(&early, Err(meerkat_comms::TransportError::Io(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused);
        if let Ok(mut connection) = early {
            connection
                .send(&envelope)
                .await
                .expect("baseline accepts a frame before ready");
            let answer = tokio::time::timeout(deadline + Duration::from_secs(2), connection.recv())
                .await
                .expect("baseline connection has a bounded outcome");
            assert!(
                answer.is_err(),
                "startup must never acknowledge before the responder runs"
            );
            eprintln!(
                "startup boundary {boundary:?}: connected before ready, then no ack: {answer:?}"
            );
        }
        let startup_finished_while_held = startup.is_finished();
        let held_queue = runtime
            .peer_ingress_queue_snapshot()
            .await
            .expect("held inbox projection");
        assert!(
            persistence
                .load_revocation(mob_id)
                .await
                .expect("read retained binding")
                .is_none()
        );
        if let Some(capabilities) = &capabilities {
            capabilities.release.add_permits(1);
        } else {
            persistence.release.add_permits(1);
        }
        let (acceptor, mut actor) = tokio::time::timeout(Duration::from_secs(5), startup)
            .await
            .expect("startup resumes")
            .expect("startup task")
            .expect("actor starts");
        actor
            .wait_for_initial_revival()
            .await
            .expect("responder readiness");
        // On the original post-commit path the unacknowledged queued revoke
        // is handed off now and writes its real durable revocation receipt.
        if held_queue.total_count != 0 {
            tokio::time::timeout(Duration::from_secs(5), async {
                while persistence
                    .load_revocation(mob_id)
                    .await
                    .expect("read late receipt")
                    .is_none()
                {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("queued baseline revoke applies after its sender left");
        }
        let revoked_before_retry = persistence
            .load_revocation(mob_id)
            .await
            .expect("read before explicit send")
            .is_some();
        eprintln!(
            "startup boundary {boundary:?}: refused={refused}, startup finished while held={startup_finished_while_held}, held={}, revoked before explicit retry={revoked_before_retry}",
            held_queue.total_count
        );
        let retry = startup_envelope(
            runtime.public_key(),
            &sender,
            match &envelope.kind {
                meerkat_comms::MessageKind::Request { params, .. } => params.clone(),
                _ => unreachable!(),
            },
            Some(meerkat_core::comms::PeerAddress::parse(&reply_address).expect("callback route")),
        );
        assert_one_startup_ack(&address, &retry).await;
        tokio::time::timeout(Duration::from_secs(5), async {
            while persistence
                .load_revocation(mob_id)
                .await
                .expect("read committed revoke")
                .is_none()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("post-ready revoke commits");
        let handed_off = runtime
            .peer_ingress_queue_snapshot()
            .await
            .expect("final inbox projection")
            .handed_off_count;
        acceptor.shutdown().await;
        actor.shutdown().await;
        assert!(
            refused,
            "startup boundary {boundary:?} accepted a connection before its responder was ready"
        );
        assert!(
            !startup_finished_while_held,
            "startup returned while a readiness obligation was held"
        );
        assert_eq!(
            held_queue.total_count, 0,
            "no pre-ready envelope may be retained"
        );
        assert!(
            !revoked_before_retry,
            "an unacknowledged pre-ready command applied after its sender left"
        );
        assert_eq!(
            handed_off, 1,
            "only the explicit post-ready envelope is handed off"
        );
        assert_eq!(
            persistence.revokes.load(Ordering::SeqCst),
            1,
            "one durable revoke write"
        );
    }

    #[tokio::test]
    async fn member_host_startup_refuses_connections_before_identity_commit() {
        assert_startup_refuses_until_ready(StartupBoundary::BeforeIdentityCommit).await;
    }

    #[tokio::test]
    async fn member_host_startup_refuses_connections_during_post_commit_recovery() {
        assert_startup_refuses_until_ready(StartupBoundary::PostCommitRecovery).await;
    }

    #[tokio::test]
    async fn member_host_startup_refuses_connections_during_initial_capability_sweep() {
        assert_startup_refuses_until_ready(StartupBoundary::InitialCapabilitySweep).await;
    }

    #[tokio::test]
    async fn member_host_startup_does_not_listen_after_recovery_actor_exits() {
        let mut persistence = StartupPersistence::new(2);
        persistence.fail_after_hold = true;
        let persistence = Arc::new(persistence);
        let (_runtime, address, startup) = start_held_member_host(Arc::clone(&persistence));
        let address = address.await.expect("bound address");
        tokio::time::timeout(Duration::from_secs(5), persistence.entered.notified())
            .await
            .expect("post-commit recovery is held");
        persistence.release.add_permits(1);
        let result = tokio::time::timeout(Duration::from_secs(5), startup)
            .await
            .expect("actor exit ends startup")
            .expect("composition task");
        let rejected = result.is_err();
        if let Ok((acceptor, actor)) = result {
            acceptor.shutdown().await;
            actor.shutdown().await;
        }
        assert!(
            rejected,
            "startup must fail when the actor exits before responder readiness"
        );
        let connection = startup_connection(&address).await;
        assert!(
            matches!(connection, Err(meerkat_comms::TransportError::Io(error)) if error.kind() == std::io::ErrorKind::ConnectionRefused),
            "failed startup leaves no listening socket"
        );
    }

    #[tokio::test]
    async fn member_host_startup_still_rejects_never_served_identity() {
        let persistence = Arc::new(StartupPersistence::new(0));
        let (_runtime, address, startup) = start_held_member_host(persistence);
        let address = address.await.expect("bound address");
        let (acceptor, mut actor) = startup.await.expect("startup task").expect("actor starts");
        actor
            .wait_for_initial_revival()
            .await
            .expect("responder readiness");
        let envelope = startup_envelope(
            meerkat_comms::Keypair::generate().public_key(),
            &meerkat_comms::Keypair::generate(),
            serde_json::json!({}),
            None,
        );
        let mut connection = startup_connection(&address)
            .await
            .expect("serving host accepts connection");
        connection
            .send(&envelope)
            .await
            .expect("write unknown-recipient envelope");
        let answer = tokio::time::timeout(Duration::from_secs(5), connection.recv()).await;
        acceptor.shutdown().await;
        actor.shutdown().await;
        assert!(
            answer
                .expect("unknown recipient is rejected promptly")
                .is_err(),
            "an identity the host never serves must receive no ack"
        );
    }

    #[cfg(feature = "openai-realtime")]
    #[tokio::test]
    async fn live_task_guard_releases_listener_on_startup_rollback() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test live listener");
        let address = listener.local_addr().expect("read test listener address");
        let task = tokio::spawn(async move {
            let _listener = listener;
            std::future::pending::<()>().await;
        });
        let guard = AbortOnDropTask::new(task);
        tokio::task::yield_now().await;

        drop(guard);

        let rebound = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                match tokio::net::TcpListener::bind(address).await {
                    Ok(listener) => break listener,
                    Err(_) => tokio::task::yield_now().await,
                }
            }
        })
        .await
        .expect("dropping the startup guard must abort the listener task");
        drop(rebound);
    }

    fn file_config() -> MobHostConfig {
        MobHostConfig {
            listen_tcp: Some("127.0.0.1:7801".to_string()),
            advertise_tcp: Some("tcp://198.51.100.7:7801".to_string()),
            identity_dir: Some(PathBuf::from("/from-file/identity")),
            descriptor_out: Some(PathBuf::from("/from-file/host-binding.json")),
            max_connections: Some(9),
            read_deadline_ms: Some(1500),
            pairing_rate: Some(3),
            live_buffer_events: Some(2048),
            ..MobHostConfig::default()
        }
    }

    #[test]
    fn flags_override_file_values() {
        let args = MobHostArgs {
            listen_tcp: Some("127.0.0.1:9000".to_string()),
            identity_dir: Some(PathBuf::from("/from-flag/identity")),
            ..MobHostArgs::default()
        };
        let resolved =
            resolve_mob_host_composition(&args, &file_config(), std::path::Path::new("/state"))
                .expect("composition resolves");
        assert_eq!(resolved.listen_tcp, "127.0.0.1:9000");
        assert_eq!(resolved.identity_dir, PathBuf::from("/from-flag/identity"));
        // Absent flags inherit file values.
        assert_eq!(
            resolved.advertise_tcp.as_deref(),
            Some("tcp://198.51.100.7:7801")
        );
        assert_eq!(
            resolved.descriptor_out,
            PathBuf::from("/from-file/host-binding.json")
        );
        assert_eq!(resolved.max_connections, Some(9));
        assert_eq!(resolved.read_deadline, Some(Duration::from_millis(1500)));
        assert_eq!(resolved.pairing_rate, Some(3));
        assert_eq!(
            resolved.live_buffer_events.map(NonZeroUsize::get),
            Some(2048)
        );
    }

    #[test]
    fn pairing_password_sources_resolve_without_persisted_config() {
        let env_args = MobHostArgs {
            pairing_password_env: Some("RKAT_MOB_HOST_PAIRING_PASSWORD".to_string()),
            ..MobHostArgs::default()
        };
        let env_secret =
            resolve_mob_host_pairing_password(&env_args, &MobHostConfig::default(), |name| {
                assert_eq!(name, "RKAT_MOB_HOST_PAIRING_PASSWORD");
                Ok("env-secret-012345678901234567890123".to_string())
            })
            .expect("environment-backed host pairing secret resolves");
        assert_eq!(
            env_secret.as_deref(),
            Some("env-secret-012345678901234567890123")
        );

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("pairing-secret");
        std::fs::write(&path, "file-secret-01234567890123456789012\r\n")
            .expect("write host pairing secret fixture");
        let file_args = MobHostArgs {
            pairing_password_file: Some(path),
            ..MobHostArgs::default()
        };
        let file_secret =
            resolve_mob_host_pairing_password(&file_args, &MobHostConfig::default(), |_| {
                Err("environment must not be read".to_string())
            })
            .expect("file-backed host pairing secret resolves");
        assert_eq!(
            file_secret.as_deref(),
            Some("file-secret-01234567890123456789012")
        );
    }

    #[test]
    fn empty_or_short_pairing_password_sources_fail_preflight() {
        for weak_secret in ["", "short"] {
            let error = resolve_mob_host_pairing_password(
                &MobHostArgs {
                    pairing_password_env: Some("RKAT_MOB_HOST_PAIRING_PASSWORD".to_string()),
                    ..MobHostArgs::default()
                },
                &MobHostConfig::default(),
                |_| Ok(weak_secret.to_string()),
            )
            .expect_err("weak environment-backed pairing secret must fail preflight");
            assert!(matches!(
                error,
                MobHostStartupError::PairingPasswordInvalid { .. }
            ));
        }

        let dir = tempfile::tempdir().expect("tempdir");
        for (name, weak_secret) in [("empty", ""), ("short", "short\n")] {
            let path = dir.path().join(name);
            std::fs::write(&path, weak_secret).expect("write weak pairing secret fixture");
            let error = resolve_mob_host_pairing_password(
                &MobHostArgs {
                    pairing_password_file: Some(path),
                    ..MobHostArgs::default()
                },
                &MobHostConfig::default(),
                |_| Err("environment must not be read".to_string()),
            )
            .expect_err("weak file-backed pairing secret must fail preflight");
            assert!(matches!(
                error,
                MobHostStartupError::PairingPasswordInvalid { .. }
            ));
        }
    }

    #[test]
    fn pairing_password_sources_are_mutually_exclusive_without_secret_disclosure() {
        let args = MobHostArgs {
            pairing_password: Some("raw-secret-must-not-appear-in-errors".to_string()),
            pairing_password_env: Some("RKAT_MOB_HOST_PAIRING_PASSWORD".to_string()),
            ..MobHostArgs::default()
        };
        let error = resolve_mob_host_pairing_password(&args, &MobHostConfig::default(), |_| {
            Ok("unused".to_string())
        })
        .expect_err("multiple host pairing secret sources must fail closed");
        assert!(matches!(
            error,
            MobHostStartupError::PairingPasswordSourceConflict
        ));
        assert!(!error.to_string().contains("raw-secret-must-not-appear"));

        let env_error = resolve_mob_host_pairing_password(
            &MobHostArgs {
                pairing_password_env: Some("MISSING_MOB_HOST_SECRET".to_string()),
                ..MobHostArgs::default()
            },
            &MobHostConfig::default(),
            |_| Err("not present".to_string()),
        )
        .expect_err("missing environment source must be typed");
        assert!(matches!(
            env_error,
            MobHostStartupError::PairingPasswordEnv { .. }
        ));
        assert_eq!(
            env_error.to_string(),
            "failed to read environment variable 'MISSING_MOB_HOST_SECRET' for mob host pairing password: not present"
        );
    }

    #[test]
    fn mob_host_debug_surfaces_redact_pairing_passwords() {
        let secret = "debug-secret-must-never-appear-0123456789";
        let args = MobHostArgs {
            pairing_password: Some(secret.to_string()),
            ..MobHostArgs::default()
        };
        let args_debug = format!("{args:?}");
        assert!(args_debug.contains("[REDACTED]"));
        assert!(!args_debug.contains(secret));

        let resolved = resolve_mob_host_composition(
            &args,
            &MobHostConfig::default(),
            std::path::Path::new("/state"),
        )
        .expect("valid host pairing secret resolves");
        let resolved_debug = format!("{resolved:?}");
        assert!(resolved_debug.contains("[REDACTED]"));
        assert!(!resolved_debug.contains(secret));
    }

    #[test]
    fn pairing_listener_is_loopback_only_before_daemon_side_effects() {
        for loopback in ["127.0.0.1:0", "[::1]:0"] {
            ensure_pairing_listener_is_loopback(loopback.parse().expect("loopback address"), true)
                .expect("pairing may be tunnelled through loopback");
        }
        let remote: std::net::SocketAddr = "0.0.0.0:7801".parse().expect("wildcard address");
        assert!(matches!(
            ensure_pairing_listener_is_loopback(remote, true),
            Err(MobHostStartupError::PairingRequiresLoopback { addr }) if addr == remote
        ));
        ensure_pairing_listener_is_loopback(remote, false)
            .expect("ordinary signed host traffic remains remotely bindable");
    }

    #[test]
    fn defaults_apply_when_flags_and_file_are_absent() {
        let resolved = resolve_mob_host_composition(
            &MobHostArgs::default(),
            &MobHostConfig::default(),
            std::path::Path::new("/state"),
        )
        .expect("composition resolves");
        assert_eq!(resolved.listen_tcp, "127.0.0.1:0");
        assert_eq!(resolved.identity_dir, PathBuf::from("/state/host-identity"));
        assert_eq!(resolved.descriptor_out, PathBuf::from("host-binding.json"));
        assert_eq!(resolved.live_buffer_events, None);
    }

    #[test]
    fn zero_resource_bounds_are_typed_startup_rejections() {
        let cases = [
            (
                "max_connections",
                MobHostConfig {
                    max_connections: Some(0),
                    ..MobHostConfig::default()
                },
            ),
            (
                "read_deadline_ms",
                MobHostConfig {
                    read_deadline_ms: Some(0),
                    ..MobHostConfig::default()
                },
            ),
            (
                "live_buffer_events",
                MobHostConfig {
                    live_buffer_events: Some(0),
                    ..MobHostConfig::default()
                },
            ),
        ];
        for (expected_field, config) in cases {
            let error = resolve_mob_host_composition(
                &MobHostArgs::default(),
                &config,
                std::path::Path::new("/state"),
            )
            .expect_err("zero resource bound must reject before startup side effects");
            assert!(matches!(
                error,
                MobHostStartupError::ResourceBoundZero { field }
                    if field == expected_field
            ));
        }
    }

    #[test]
    fn isolated_realm_is_a_typed_startup_reject() {
        // §W4.1 row: `--isolated` ⇒ typed reject (R2 — bind facts and host
        // identity must survive restarts). The guard is the FIRST statement
        // of run_mob_host, so pinning the decision table pins the daemon.
        assert!(matches!(
            ensure_durable_realm(RealmOrigin::Generated),
            Err(MobHostStartupError::IsolatedRealmUnsupported)
        ));
        assert!(ensure_durable_realm(RealmOrigin::Workspace).is_ok());
        assert!(ensure_durable_realm(RealmOrigin::Explicit).is_ok());
    }

    #[test]
    fn live_ws_without_advertise_is_a_typed_startup_reject() {
        let args = MobHostArgs {
            live_ws: Some("127.0.0.1:7802".to_string()),
            ..MobHostArgs::default()
        };
        let err = resolve_mob_host_composition(
            &args,
            &MobHostConfig::default(),
            std::path::Path::new("/state"),
        )
        .expect_err("live_ws without advertise must reject");
        assert!(matches!(err, MobHostStartupError::LiveWsAdvertiseRequired));
    }

    #[test]
    fn live_ws_advertise_must_be_ws_or_wss() {
        let args = MobHostArgs {
            live_ws: Some("127.0.0.1:7802".to_string()),
            live_ws_advertise: Some("https://host.example/live".to_string()),
            ..MobHostArgs::default()
        };
        let err = resolve_mob_host_composition(
            &args,
            &MobHostConfig::default(),
            std::path::Path::new("/state"),
        )
        .expect_err("non-ws scheme must reject");
        assert!(matches!(
            err,
            MobHostStartupError::LiveWsAdvertiseInvalid { .. }
        ));
    }

    #[test]
    fn live_ws_advertise_must_be_an_absolute_base_url() {
        for invalid in [
            "ws://",
            "ws:///live",
            "wss:////host.example/live",
            "wss://host.example/live?token=secret",
            "wss://host.example/live#fragment",
            "wss://user:secret@host.example/live",
        ] {
            let args = MobHostArgs {
                live_ws: Some("127.0.0.1:7802".to_string()),
                live_ws_advertise: Some(invalid.to_string()),
                ..MobHostArgs::default()
            };
            let err = resolve_mob_host_composition(
                &args,
                &MobHostConfig::default(),
                std::path::Path::new("/state"),
            )
            .expect_err("malformed live base URL must reject");
            assert!(matches!(
                err,
                MobHostStartupError::LiveWsAdvertiseInvalid { .. }
            ));
        }
    }

    #[test]
    fn live_ws_advertise_is_canonicalized_for_path_joining() {
        for (advertised, expected) in [
            ("wss://host.example/", "wss://host.example"),
            ("wss://host.example/prefix/", "wss://host.example/prefix"),
            (
                " \twSs://HOST.EXAMPLE/prefix/\r\n",
                "wss://host.example/prefix",
            ),
        ] {
            let args = MobHostArgs {
                live_ws: Some("127.0.0.1:7802".to_string()),
                live_ws_advertise: Some(advertised.to_string()),
                ..MobHostArgs::default()
            };
            let resolved = resolve_mob_host_composition(
                &args,
                &MobHostConfig::default(),
                std::path::Path::new("/state"),
            )
            .expect("valid live advertise base");
            assert_eq!(resolved.live_ws_advertise.as_deref(), Some(expected));
        }
    }

    #[test]
    fn descriptor_file_is_written_0600_and_atomically_replaced() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("host-binding.json");
        let sink = DescriptorFileSink::new(path.clone());
        sink.publish("{\"kind\":\"host\"}").expect("first write");
        sink.publish("{\"kind\":\"host\",\"v\":2}")
            .expect("rewrite");
        let contents = std::fs::read_to_string(&path).expect("read back");
        assert!(contents.contains("\"v\":2"));
        assert_eq!(
            std::fs::read_dir(dir.path())
                .expect("list descriptor directory")
                .count(),
            1,
            "successful atomic replacement leaves no staging file"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path)
                .expect("metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "descriptor must be owner-only");
        }
    }

    #[tokio::test]
    async fn binding_presence_walk_is_presence_only_and_fails_closed_on_unknown_binding() {
        let config = Config::default();
        let with_anthropic = |key: &str| -> Option<String> {
            (key == "ANTHROPIC_API_KEY").then(|| "present".to_string())
        };
        // None binding ⇒ the provider's default chain (env-default included).
        let present = probe_binding_presence_with_lookup(
            &config,
            Provider::Anthropic,
            None,
            None,
            None,
            &with_anthropic,
        )
        .await
        .expect("probe runs");
        assert!(present);
        let absent = probe_binding_presence_with_lookup(
            &config,
            Provider::OpenAI,
            None,
            None,
            None,
            &with_anthropic,
        )
        .await
        .expect("probe runs");
        assert!(!absent);
        // A named binding that resolves no candidate chain is typed absence,
        // never a probe fault (the machine composes the reject verdict).
        let binding = meerkat_core::AuthBindingRef {
            realm: meerkat_core::connection::RealmId::parse("nonexistent-realm").expect("realm id"),
            binding: meerkat_core::connection::BindingId::parse("nonexistent-binding")
                .expect("binding id"),
            profile: None,
            origin: meerkat_core::connection::BindingOrigin::Configured,
        };
        let unresolved = probe_binding_presence_with_lookup(
            &config,
            Provider::Anthropic,
            Some(&binding),
            None,
            None,
            &with_anthropic,
        )
        .await
        .expect("probe runs");
        assert!(!unresolved);
    }

    #[tokio::test]
    async fn probe_reports_env_backed_provider_presence_only() {
        // Default config: every provider resolves through the synthetic
        // env-default candidate; presence is decided by the injected lookup
        // (RKAT_ prefix wins), with zero network by construction — the probe
        // takes no client and no resolver registry.
        let config = Config::default();
        let with_anthropic = |key: &str| -> Option<String> {
            (key == "ANTHROPIC_API_KEY").then(|| "present".to_string())
        };
        let resolved = probe_resolvable_providers_with_lookup(&config, None, None, &with_anthropic)
            .await
            .expect("probe runs");
        assert!(resolved.contains(&Provider::Anthropic));
        assert!(!resolved.contains(&Provider::OpenAI));

        let with_rkat_override = |key: &str| -> Option<String> {
            (key == "RKAT_OPENAI_API_KEY").then(|| "present".to_string())
        };
        let resolved =
            probe_resolvable_providers_with_lookup(&config, None, None, &with_rkat_override)
                .await
                .expect("probe runs");
        assert!(resolved.contains(&Provider::OpenAI));

        let empty = |_: &str| -> Option<String> { None };
        let resolved = probe_resolvable_providers_with_lookup(&config, None, None, &empty)
            .await
            .expect("probe runs");
        assert!(resolved.is_empty());
    }

    // ---- the resident members' schedule tools ----

    use meerkat_core::types::SessionId;
    use serde_json::{Value, json};

    /// The host actor's row for the resident member `member` of mob `mob_id`
    /// on `session_id`.
    fn resident_row(
        session_id: &SessionId,
        mob_id: &str,
        member: &str,
    ) -> meerkat_mob::runtime::host_observation::SessionObservationFacts {
        meerkat_mob::runtime::host_observation::SessionObservationFacts {
            incarnation: meerkat_contracts::wire::supervisor_bridge::BridgeMemberIncarnation {
                mob_id: mob_id.to_string(),
                agent_identity: member.to_string(),
                host_id: "host-1".to_string(),
                binding_generation: 1,
                member_session_id: session_id.to_string(),
                generation: 1,
                fence_token: 1,
            },
            mob_id: mob_id.to_string(),
            agent_identity: member.to_string(),
            generation: 1,
            fence_token: 1,
            generation_start_seq: 1,
            pending_turns: Vec::new(),
            turn_outcomes: Vec::new(),
        }
    }

    /// The member host's schedule tools as the daemon composes them, over a
    /// schedule service of their own, with the residents `rows` published
    /// when `rows` is given. The sender keeps the projection alive.
    fn member_host_tools(
        rows: Option<&[(&SessionId, &str, &str)]>,
    ) -> (
        meerkat::ScheduleService,
        Arc<dyn meerkat_core::AgentToolDispatcher>,
        Option<watch::Sender<HostObservationProjection>>,
    ) {
        let service =
            meerkat::ScheduleService::new(Arc::new(meerkat::MemoryScheduleStore::default()));
        let composed = MemberHostScheduleTools::over(&service);
        let published = rows.map(|rows| {
            let (sender, receiver) = watch::channel(HostObservationProjection {
                sessions: rows
                    .iter()
                    .map(|(session_id, mob_id, member)| {
                        (
                            session_id.to_string(),
                            resident_row(session_id, mob_id, member),
                        )
                    })
                    .collect(),
            });
            composed.residents_published(receiver);
            sender
        });
        (service, composed.tools(), published)
    }

    /// The dispatch context of a tool call the turn of `session` makes.
    fn turn_of(session: &SessionId) -> meerkat_core::ToolDispatchContext {
        meerkat_core::ToolDispatchContext::default().with_runtime_identity(session.clone(), None)
    }

    async fn schedule_call(
        tools: &Arc<dyn meerkat_core::AgentToolDispatcher>,
        context: &meerkat_core::ToolDispatchContext,
        name: &str,
        args: Value,
    ) -> Result<Value, meerkat_core::ToolError> {
        let raw = serde_json::value::RawValue::from_string(args.to_string()).expect("arguments");
        let outcome = tools
            .dispatch_with_context(
                meerkat_core::types::ToolCallView {
                    id: "a-schedule-call",
                    name,
                    args: &raw,
                },
                context,
            )
            .await?;
        Ok(serde_json::from_str(&outcome.result.text_content()).expect("a JSON answer"))
    }

    fn schedule_of(name: &str, target: Value) -> Value {
        json!({
            "name": name,
            "trigger": {
                "type": "once",
                "due_at_utc": (chrono::Utc::now() + chrono::Duration::days(1)).to_rfc3339(),
            },
            "target": target,
        })
    }

    /// A target that names the member `member` of mob `mob_id` by its stable
    /// schedule identity.
    fn member_identity_target(mob_id: &str, member: &str) -> Value {
        let identity =
            meerkat::surface::mob_member_schedule_identity(&meerkat_core::MobMemberBinding {
                mob_id: mob_id.to_string(),
                role: "worker".to_string(),
                member: member.to_string(),
            });
        json!({
            "target_kind": "identity",
            "type": "resumable_identity",
            "identity": identity,
            "action": { "type": "prompt", "prompt": "A scheduled note." },
        })
    }

    fn session_target(session: &SessionId) -> Value {
        json!({
            "target_kind": "session",
            "type": "resumable_session",
            "session_id": session,
            "action": { "type": "prompt", "prompt": "A scheduled note." },
        })
    }

    fn is_not_a_peer(answer: &Result<Value, meerkat_core::ToolError>) -> bool {
        matches!(
            answer,
            Err(meerkat_core::ToolError::PolicyDenied { denial })
                if denial.code == meerkat::SCHEDULE_TARGET_NOT_A_PEER
        )
    }

    /// A resident member's schedule for itself is taken, by its stable
    /// identity and by its session. Its schedule for another resident
    /// member, of its mob or of another, is refused with the very answer a
    /// name no member holds gets, by a create and by an update that
    /// retargets its own schedule, and nothing is written for it.
    #[tokio::test]
    async fn a_resident_members_schedule_is_taken_for_itself_and_refused_for_another_resident() {
        let (anna, boris, carl) = (SessionId::new(), SessionId::new(), SessionId::new());
        let (service, tools, _published) = member_host_tools(Some(&[
            (&anna, "desk", "anna"),
            (&boris, "desk", "boris"),
            (&carl, "yard", "carl"),
        ]));
        let as_anna = turn_of(&anna);

        let own = schedule_call(
            &tools,
            &as_anna,
            "meerkat_schedule_create",
            schedule_of("own", member_identity_target("desk", "anna")),
        )
        .await
        .expect("a resident member schedules for itself by its identity");
        schedule_call(
            &tools,
            &as_anna,
            "meerkat_schedule_create",
            schedule_of("own session", session_target(&anna)),
        )
        .await
        .expect("a resident member schedules for itself by its session");
        let before = service.list().await.expect("the schedules are read");
        assert_eq!(before.len(), 2);

        let mut by_identity = Vec::new();
        for (mob_id, member) in [("desk", "boris"), ("yard", "carl"), ("desk", "nobody")] {
            for (verb, args) in [
                (
                    "meerkat_schedule_create",
                    schedule_of("late", member_identity_target(mob_id, member)),
                ),
                (
                    "meerkat_schedule_update",
                    json!({
                        "schedule_id": own["schedule_id"],
                        "target": member_identity_target(mob_id, member),
                    }),
                ),
            ] {
                let answer = schedule_call(&tools, &as_anna, verb, args).await;
                assert!(
                    is_not_a_peer(&answer),
                    "{verb} for {mob_id}/{member} is refused as a target that is not a peer: \
                     {answer:?}"
                );
                by_identity.push(format!("{verb}: {:?}", answer.err()));
            }
        }
        assert_eq!(
            by_identity[..2],
            by_identity[2..4],
            "a resident of another mob answers as a resident of the writer's mob does"
        );
        assert_eq!(
            by_identity[..2],
            by_identity[4..],
            "a name no member holds answers as a resident member does"
        );

        let mut by_session = Vec::new();
        for session in [&boris, &carl, &SessionId::new()] {
            let answer = schedule_call(
                &tools,
                &as_anna,
                "meerkat_schedule_create",
                schedule_of("late", session_target(session)),
            )
            .await;
            assert!(
                is_not_a_peer(&answer),
                "a schedule for another session is refused: {answer:?}"
            );
            by_session.push(format!("{:?}", answer.err()));
        }
        assert_eq!(by_session[0], by_session[1]);
        assert_eq!(
            by_session[0], by_session[2],
            "a session no resident holds answers as a resident's does"
        );
        assert_eq!(
            service.list().await.expect("the schedules are read"),
            before,
            "nothing is written for another member"
        );
    }

    /// A session's turn that is no resident member's names no resident
    /// member either: refused as for a name no member holds. The host's own
    /// call, of no session's turn, is not judged.
    #[tokio::test]
    async fn only_a_resident_member_itself_schedules_for_a_resident_member() {
        let (anna, visitor) = (SessionId::new(), SessionId::new());
        let (service, tools, _published) = member_host_tools(Some(&[(&anna, "desk", "anna")]));
        let as_visitor = turn_of(&visitor);

        let mut refused = Vec::new();
        for target in [
            member_identity_target("desk", "anna"),
            member_identity_target("desk", "nobody"),
        ] {
            let answer = schedule_call(
                &tools,
                &as_visitor,
                "meerkat_schedule_create",
                schedule_of("late", target),
            )
            .await;
            assert!(is_not_a_peer(&answer), "{answer:?}");
            refused.push(format!("{:?}", answer.err()));
        }
        assert_eq!(refused[0], refused[1]);
        let by_session = schedule_call(
            &tools,
            &as_visitor,
            "meerkat_schedule_create",
            schedule_of("late", session_target(&anna)),
        )
        .await;
        assert!(is_not_a_peer(&by_session), "{by_session:?}");
        assert!(
            service
                .list()
                .await
                .expect("the schedules are read")
                .is_empty(),
            "nothing is written"
        );

        schedule_call(
            &tools,
            &as_visitor,
            "meerkat_schedule_create",
            schedule_of("own", session_target(&visitor)),
        )
        .await
        .expect("a session schedules for itself");
        schedule_call(
            &tools,
            &meerkat_core::ToolDispatchContext::default(),
            "meerkat_schedule_create",
            schedule_of("the host's", member_identity_target("desk", "anna")),
        )
        .await
        .expect("the host's own write is not judged");
    }

    /// Until the host actor's residents are published, a session's schedule
    /// write is answered as temporarily unavailable, never taken; the host's
    /// own call is taken.
    #[tokio::test]
    async fn a_schedule_write_before_the_residents_are_published_is_not_taken() {
        let writer = SessionId::new();
        let (service, tools, _published) = member_host_tools(None);
        let early = schedule_call(
            &tools,
            &turn_of(&writer),
            "meerkat_schedule_create",
            schedule_of("early", member_identity_target("desk", "anna")),
        )
        .await;
        assert!(
            matches!(&early, Err(meerkat_core::ToolError::Unavailable { .. })),
            "who is resident cannot be read yet: {early:?}"
        );
        assert!(
            service
                .list()
                .await
                .expect("the schedules are read")
                .is_empty(),
            "nothing is written"
        );
        schedule_call(
            &tools,
            &meerkat_core::ToolDispatchContext::default(),
            "meerkat_schedule_create",
            schedule_of("the host's", member_identity_target("desk", "anna")),
        )
        .await
        .expect("the host's own write is not judged");
    }

    /// A target that is a session created on demand.
    fn fresh_session_target() -> Value {
        json!({
            "target_kind": "session",
            "type": "materialize_on_demand_session",
            "create": { "model": "gpt-5.4" },
            "action": { "type": "prompt", "prompt": "Run the report." },
        })
    }

    fn refused_session_creation(answer: &Result<Value, meerkat_core::ToolError>) -> bool {
        matches!(
            answer,
            Err(meerkat_core::ToolError::PolicyDenied { denial })
                if denial.code == "schedule_session_creation_not_allowed"
        )
    }

    /// A schedule whose target is a session created on demand is the member
    /// host's own to write: a resident member's is refused, by a create and
    /// by an update of one the host wrote, and so is one a session that is
    /// no resident member writes. Nothing is written for either. The host's
    /// own call writes one as before.
    #[tokio::test]
    async fn a_schedule_that_creates_a_session_is_the_member_hosts_to_write() {
        let (anna, visitor) = (SessionId::new(), SessionId::new());
        let (service, tools, _published) = member_host_tools(Some(&[(&anna, "desk", "anna")]));
        for (writer, session) in [("a resident member", &anna), ("another session", &visitor)] {
            let created = schedule_call(
                &tools,
                &turn_of(session),
                "meerkat_schedule_create",
                schedule_of("fresh", fresh_session_target()),
            )
            .await;
            assert!(
                refused_session_creation(&created),
                "{writer}'s schedule that creates a session is refused: {created:?}"
            );
        }
        assert!(
            service
                .list()
                .await
                .expect("the schedules are read")
                .is_empty(),
            "nothing is written"
        );

        let hosts = schedule_call(
            &tools,
            &meerkat_core::ToolDispatchContext::default(),
            "meerkat_schedule_create",
            schedule_of("the host's", fresh_session_target()),
        )
        .await
        .expect("the host's own call writes one");
        let stored = service.list().await.expect("the schedules are read");
        assert_eq!(stored.len(), 1);
        let updated = schedule_call(
            &tools,
            &turn_of(&anna),
            "meerkat_schedule_update",
            json!({ "schedule_id": hosts["schedule_id"], "name": "renamed" }),
        )
        .await;
        assert!(
            refused_session_creation(&updated),
            "a resident member's update of a schedule that creates a session is refused: \
             {updated:?}"
        );
        assert_eq!(
            service.list().await.expect("the schedules are read"),
            stored,
            "the schedule is as it was"
        );
    }

    /// A resident member's schedule for a member of a mob nobody holds is
    /// refused with the answer a name no member of its own mob holds gets,
    /// by its identity and by a member target.
    #[tokio::test]
    async fn a_resident_members_schedule_for_a_mob_nobody_holds_is_refused_as_any_other() {
        let anna = SessionId::new();
        let (service, tools, _published) = member_host_tools(Some(&[(&anna, "desk", "anna")]));
        let member_target = |mob_id: &str, member: &str| {
            json!({
                "target_kind": "mob",
                "type": "member",
                "mob_id": mob_id,
                "member_id": member,
                "action": { "type": "send", "content": "A scheduled note." },
            })
        };
        let mut answers = Vec::new();
        for (mob_id, member) in [("desk", "nobody"), ("no-such-mob", "anna")] {
            for target in [
                member_identity_target(mob_id, member),
                member_target(mob_id, member),
            ] {
                let answer = schedule_call(
                    &tools,
                    &turn_of(&anna),
                    "meerkat_schedule_create",
                    schedule_of("late", target),
                )
                .await;
                assert!(
                    is_not_a_peer(&answer),
                    "a schedule for {mob_id}/{member} is refused: {answer:?}"
                );
                answers.push(format!("{:?}", answer.err()));
            }
        }
        assert_eq!(
            answers[..2],
            answers[2..],
            "a mob nobody holds answers as a name no member holds does"
        );
        assert!(
            service
                .list()
                .await
                .expect("the schedules are read")
                .is_empty(),
            "nothing is written"
        );
    }
}
