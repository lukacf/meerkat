//! The conventional Meta gateway: the Console and admin surfaces over one
//! mob (`config/contacts.toml`, `config/access.toml`).
//!
//! It keeps no durable decisions and declares no decision ingresses, so it
//! does not check the ingress names of the access configuration's approver
//! map against any declaration (`unknown_ingress` is never its answer). An
//! access file shared with an `rpc_gateway` is edited through that
//! `rpc_gateway`, which declares the ingresses (`runtime_options.decisions`)
//! and refuses an edit that names another.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, anyhow};
use meerkat::{AgentFactory, Config, FactoryAgentBuilder, PersistentSessionService};
use meerkat_meta::contact_directory::ContactDirectory;
use meerkat_meta::runtime::cross_mob_control::{
    ControlAuthorizer, ControlGrantTable, ControlListenAddr,
};
use meerkat_meta::shutdown_signal::ShutdownSignal;
use meerkat_meta::{
    Base64BlobStoreAdapter, BigQueryNaming, BinaryBlobStore, ConsolePolicy, ConsoleUiConfig,
    ConventionalPaths, GatewayPeerKeys, META_CONTRACT_VERSION, MetaStorageLayout,
    MobBootstrapOptions, MobBootstrapSpec, ObjectStoreBlobStore, RuntimeDecisionState,
    load_console_ui_config_from_path_for_realm,
    mob_handle_runtime::mob_definition_may_use_image_generation,
};
use meerkat_mob::ids::AgentIdentity;
use meerkat_mob::{MobDefinition, ProfileName, SpawnMemberSpec};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, BufReader};

const FALLBACK_TEMPLATE_VERSION: &str = "tux-fallback-v2";

/// Durable schedule service + the concrete persistent session service it shares
/// with the firing host (the `dyn MobSessionService` returned for the spec can't
/// drive the runtime-backed schedule host, which needs the concrete type).
type ScheduleHostInputs = (
    meerkat::ScheduleService,
    meerkat_meta::schedule_wiring::ScheduleMobTargetRegistry,
    Arc<PersistentSessionService<FactoryAgentBuilder>>,
    PathBuf,
    meerkat_meta::schedule_wiring::ScheduleFiringHostBinding,
);
/// WorkGraph wiring from a durable attach: the realm-scoped service, the
/// tool-plane admission slot the bootstrap spec must register, the state
/// dir for the cross-process admission sidecar (the store file is shareable
/// across processes), the launch pursuit, and the pair of stores from
/// which an authoritative gateway may take its register.
type WorkGraphParts = (
    meerkat::WorkGraphService,
    meerkat_meta::workgraph_admission::WorkGraphAdmissionSlot,
    PathBuf,
    meerkat_mob::WorkGraphPursuit,
    meerkat_meta::workgraph_wiring::WorkGraphStores,
);

/// The launch's pursuit of WorkGraph work over `service`, the launch's
/// WorkGraph service: it asks once at the host start what attention turn
/// each member of the launch mob is owed, and weighs committed writes only
/// when the host opted in to the attention ledger, which the pursuit reads
/// from the service. The launch goes on with the pursuit's value of the
/// service, which answers the goal status read's start-pass member; the
/// runtime's bootstrap attaches the pursuit after the WorkGraph's start
/// steps.
fn launch_workgraph_pursuit(service: meerkat::WorkGraphService) -> meerkat_mob::WorkGraphPursuit {
    meerkat_meta::workgraph_pursuit::launch_pursuit(service)
}

/// This binary's own tracing target. Feeds
/// `gateway_composition::default_tracing_filter`, which builds the same
/// filter string this binary used to carry as its own constant: this crate's
/// own targets at INFO, dependencies at WARN. The one-time head-canonical
/// conversion and the storage maintenance verbs report progress at INFO from
/// `meerkat_meta`; a blanket "warn" default hid them.
const GATEWAY_TRACING_TARGET: &str = "meta_gateway";
type PersistentSessionServiceParts = (
    Arc<dyn meerkat_mob::MobSessionService>,
    Arc<meerkat_runtime::MeerkatMachine>,
    Arc<dyn BinaryBlobStore>,
    meerkat_meta::HostBlobStores,
    Option<ScheduleHostInputs>,
    Option<WorkGraphParts>,
    meerkat_meta::storage_health::ResolvedStorageSummary,
    Arc<dyn meerkat_meta::identity_first::CommittedBoundaryRecoverer>,
    Arc<dyn meerkat_runtime::RuntimeStore>,
    ConsoleLiveInputs,
    meerkat_meta::mob_handle_runtime::MobRuntimeDelivery,
    meerkat_meta::memory::dispatch_taint::HostDefaultDecoratorSource,
);
type ConsoleLiveInputs = (
    Arc<PersistentSessionService<FactoryAgentBuilder>>,
    Arc<meerkat_runtime::MeerkatMachine>,
    AgentFactory,
    Config,
    AgentMobToolsSlot,
);
type AgentMobToolsSlot =
    Arc<std::sync::RwLock<Option<Arc<dyn meerkat_core::service::MobToolsFactory>>>>;

#[derive(Debug, Deserialize)]
struct InitParams {
    workspace_root: Option<PathBuf>,
    project_root: Option<PathBuf>,
    context_root: Option<PathBuf>,
    runtime_root: Option<PathBuf>,
    store_path: Option<PathBuf>,
    persistent_sessions: Option<bool>,
    /// Explicit authenticated HTTP voice registration, using the shared
    /// OpenAI profile shape. Requires persistent sessions and auth_config.
    console_voice: Option<Value>,
    /// Same explicit JWT console authentication contract as rpc_gateway.
    auth_config: Option<Value>,
    realm: Option<String>,
    isolated: Option<bool>,
    surface: Option<String>,
    runtime_profile: Option<String>,
    console_read_only: Option<bool>,
    /// Whether the console this gateway serves lists the mobs nested under
    /// its own mob, with the name and meaning of `rpc_gateway`'s
    /// `runtime_options.console_list_nested_mobs`. Absent, it does.
    console_list_nested_mobs: Option<bool>,
    /// Whether the console this gateway serves mounts its MCP door,
    /// `POST /console/mcp`, with the name and meaning of `rpc_gateway`'s
    /// `runtime_options.console_mcp`. Absent, it does not.
    console_mcp: Option<bool>,
    /// How long the console log keeps the frames retention removes: the
    /// object `rpc_gateway` takes as `runtime_options.console_log`
    /// (`{retention_ms?}`), through the same parser and the same refusals.
    /// Absent, or an object without `retention_ms`, the log keeps every
    /// frame. It is this launch's own choice and joins no resume key: a
    /// launch that is answered from the registry (`--resume-from-registry`)
    /// starts nothing, and the runtime that answers it keeps the retention
    /// its own launch declared.
    #[serde(default)]
    console_log: Option<Value>,
    /// The origins of other gateways' Console pages that may read this
    /// gateway's Console routes: the list `rpc_gateway` takes as
    /// `runtime_options.console_allowed_origins`, through the same parser
    /// and the same refusals. Absent, `null` or empty, the gateway answers
    /// no origin but its own page's, as before the option. A launch with
    /// `--resume-from-registry` is answered only by a live runtime that
    /// lists the same origins; the launch's fingerprint and the default
    /// mob's id do not follow the list.
    #[serde(default)]
    console_allowed_origins: Option<Value>,
    /// Run this gateway identity-first (downstream ask K0): durable
    /// identities with continuity records, lease-fenced embodiment, and the
    /// tolerant identity lifecycle paths — instead of the session-owned
    /// mob-member surface (where the ask-20 retire/respawn class lives).
    identity_first: Option<bool>,
    /// Desired identity roster for `identity_first: true` — restored at boot
    /// and reconciled thereafter. `meta/ensure_member` adds to it at
    /// runtime.
    identity_roster: Option<Vec<meerkat_meta::identity_first::DurableAgentSpec>>,
    /// Mob announcements: the object `rpc_gateway` takes as
    /// `runtime_options.mob_announcements` (`{enabled, batch?,
    /// retention_ms?, member_limits?, child_member_limits?}`), through the
    /// same parser and the same refusals. Needs the identity-first runtime
    /// (the default) and `persistent_sessions: true`.
    #[serde(default)]
    mob_announcements: Option<Value>,
    /// The host's work order exchange declaration for this launch: the
    /// TOML document `rpc_gateway` takes as
    /// `runtime_options.work_order_exchange_toml`, through the same parser
    /// and the same refusal. A newer one than the applied declaration is
    /// recorded at init, and while it stands it is the operator's apply
    /// for the launch. A launch that is answered from the registry
    /// (`--resume-from-registry`) starts nothing and declares nothing, so
    /// the document's text, as the launch gave it, joins the resume key:
    /// such a launch is answered only by a live runtime whose own launch
    /// carried the same text, and a launch that carries none only by one
    /// that carried none.
    #[serde(default)]
    work_order_exchange_toml: Option<String>,
    /// The scoped tool grants' maximum lifetime: the object `rpc_gateway`
    /// takes as `runtime_options.tool_grants` (`{max_lifetime_ms?}`), through
    /// the same parser and refusal. The runtime takes it as its grant policy
    /// at init; without it the runtime's default of 24 hours stands.
    #[serde(default)]
    tool_grants: Option<Value>,
    /// Whether this gateway offers its mobs' members the responsibility
    /// register's tools (`workgraph_register_*`), with the name and meaning
    /// of `rpc_gateway`'s `runtime_options.work_register_tools`. Absent or
    /// false, it offers none. The register's store is this launch's own
    /// WorkGraph store; a launch whose WorkGraph store does not open offers
    /// none and logs one warning. A launch with `--resume-from-registry` is
    /// answered only by a live runtime that made the same choice.
    #[serde(default)]
    work_register_tools: Option<bool>,
    /// Member role migrations this activation is authorized to perform, e.g.
    /// `[{"identity": "domain:automation", "from_role": "domain"}]`.
    ///
    /// A durable member whose role changed refuses to resume
    /// (`MobError::MemberRoleMigrationRequired`) until the host names it here,
    /// which is deliberate: an unintended role edit must not silently restamp
    /// a member's durable role, comms name and binding. Declaring the
    /// migration is the host asserting "yes, this identity moved, and it moved
    /// FROM this role".
    ///
    /// Boot-scoped. It is read once into the session bridge, never persisted,
    /// and gone the moment it is absent from the next boot payload. Meerkat
    /// re-verifies the declared predecessor against durable state, so a
    /// mistyped `from_role` refuses rather than restamps, and it ignores the
    /// declaration entirely once the roles already agree - so leaving a
    /// completed migration in the payload is inert, not a repeat restamp.
    #[serde(default)]
    role_migrations: Option<Vec<meerkat_meta::identity_first::RoleMigrationDeclaration>>,
    /// Host-level session-compaction policy for every agent this gateway
    /// builds (`{"auto_compact_threshold": 120000, ...}`). Absent, the
    /// gateway inherits meerkat's model-aware default —
    /// `context_window * 4 / 5`, i.e. `840_000` tokens on a million-token
    /// model, which in practice never fires. Validated at init through
    /// [`meerkat_meta::parse_compaction_policy`].
    compaction: Option<Value>,
    /// Meerkat host `config.toml` for every agent this gateway builds: the
    /// `[self_hosted]`, `[realm]` and `[models]` tables meerkat keeps out of
    /// `mob.toml`. Absent, `<workspace>/.rkat/config.toml` is adopted when it
    /// exists; otherwise agents build from meerkat's default config as
    /// before. A named file that is missing or malformed refuses init. A
    /// relative path resolves against the launch directory.
    meerkat_config_path: Option<PathBuf>,
    /// The provider credentials directory every agent this gateway builds
    /// resolves and persists provider credentials in, in place of the
    /// process default (`<config dir>/meerkat/credentials`, which every
    /// process of the OS user shares). An absolute path, opened once at
    /// init (the directory is created when missing); a root that cannot be
    /// opened refuses init, never falling back to the default. It joins the
    /// resume key: a launch never resumes a runtime that keeps its
    /// credentials elsewhere.
    provider_credentials_root: Option<PathBuf>,
    /// HTTP listener bind address, `HOST:PORT` (default `127.0.0.1:0`:
    /// loopback, ephemeral port). Wins over `--http-listen` and
    /// `META_HTTP_LISTEN_ADDR`. A non-loopback address is refused unless
    /// `allow_remote` acknowledges the exposure. Without auth_config the
    /// console is open, so loopback remains the default protection.
    http_listen: Option<String>,
    /// Explicit acknowledgement that `http_listen` exposes the listener
    /// beyond this host; also `--allow-remote` or `META_HTTP_ALLOW_REMOTE=1`.
    /// Same word and rule as `--allow-remote` on `rkat-rpc --tcp`.
    allow_remote: Option<bool>,
    /// Base URL clients reach this gateway at through a proxy. Reported back
    /// as `http_public_base_url` (and remembered for a resumed launch); never
    /// used to bind.
    http_public_base_url: Option<String>,
    /// Present ONLY so it can be refused.
    ///
    /// `meta_gateway` does not build the application tool-policy registry;
    /// `rpc_gateway` does. `InitParams` carries no `deny_unknown_fields`, so
    /// without this field serde drops the key and a host that compiled,
    /// reviewed and deployed an artifact gets no registry, no error and no
    /// warning - the exact "looks deployed, does nothing" state the
    /// wrong-id-space refusal in `member_tool_policy` exists to prevent, one
    /// layer up and on the other binary. Refusing is not a narrower feature
    /// than implementing it here; it is the difference between a host knowing
    /// and not knowing.
    #[serde(default)]
    application_tool_policies: Option<Value>,
    /// Present ONLY so it can be refused. An authenticated prepared
    /// application needs this binary's roster owner (`MutableRosterProvider`)
    /// and its live-registry resume comparison to carry the authenticated
    /// selection, and neither does yet; accepting it would let a resumed init
    /// or the workspace definition stand in for the authenticated one. It
    /// takes effect on the rpc_gateway binary, through its native host.
    #[serde(default)]
    prepared_application: Option<Value>,
    /// Present ONLY so it can be refused, same rule as `application_tool_policies`.
    ///
    /// The whole `runtime_options` object (demo_llm, max_sessions,
    /// identity_bootstrap_mode, experimental_live, and #376's
    /// declare_spec_update) is an rpc_gateway protocol; this binary parses none
    /// of it. `InitParams` carries no `deny_unknown_fields`, so without this
    /// field serde dropped the object and every option inside it in silence -
    /// an operator who declared a spec update against this binary would boot into
    /// the exact pinned-definition refusal the declaration exists to clear, with
    /// no sign it was ever read. Both SDKs let the operator point at either
    /// binary (`gateway_bin` / `gatewayBin`), so the wrong-binary case is real.
    #[serde(default)]
    runtime_options: Option<Value>,
}

#[derive(Debug, Serialize, Deserialize, Default)]
struct RuntimeRegistry {
    entries: Vec<RuntimeRegistryEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RuntimeRegistryEntry {
    key: String,
    runtime_id: String,
    http_base_url: String,
    pid: u32,
    updated_at_ms: u64,
    /// Dialable cross-mob control-listener address of the live gateway, so
    /// a resumed launch can still report it. Serde-defaulted: registries
    /// written by older gateways simply resume with no control address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    control_listen_address: Option<String>,
    /// Proxy-facing base URL the live gateway was launched with, so a
    /// resumed launch reports the same one. Serde-defaulted for registries
    /// written by older gateways.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    http_public_base_url: Option<String>,
}

fn current_time_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn short_hash(value: &str) -> String {
    value.chars().take(8).collect()
}

fn load_registry(path: &Path) -> RuntimeRegistry {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Escalation routes from the optional `[escalation]` table of
/// `config/gating.toml`. Other tables in that file are left to their own
/// readers; an unknown key inside `[escalation]` fails the load.
fn load_gating_escalation_routes(
    path: &Path,
) -> anyhow::Result<meerkat_meta::GatingEscalationRoutes> {
    #[derive(serde::Deserialize)]
    struct GatingToml {
        #[serde(default)]
        escalation: Option<meerkat_meta::GatingEscalationRoutes>,
    }
    let text = std::fs::read_to_string(path)?;
    let parsed: GatingToml = toml::from_str(&text)?;
    let routes = parsed.escalation.unwrap_or_default();
    routes.validate().map_err(|error| anyhow!(error))?;
    Ok(routes)
}

fn save_registry(path: &Path, registry: &RuntimeRegistry) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(registry)?;
    fs::write(path, text)?;
    Ok(())
}

async fn url_is_alive(url: &str) -> bool {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(1))
        .build()
    {
        Ok(client) => client,
        Err(_) => return false,
    };

    client
        .get(format!("{}/healthz", url.trim_end_matches('/')))
        .send()
        .await
        .map(|response| response.status().is_success())
        .unwrap_or(false)
}

fn conventional_paths(workspace_root: &Path) -> ConventionalPaths {
    ConventionalPaths::discover(
        workspace_root.join("config"),
        workspace_root.join("deployment"),
    )
    .with_meerkat_config_from_workspace(workspace_root)
}

/// The configuration files and roots a launch names or adopts, for
/// [`meerkat_meta::gateway_composition::declare_host_paths`]: the
/// workspace's `config/`, `deployment/`, `skills/`, `hooks/` and `mcp/`
/// directories (the directories the gateway counts as its configuration),
/// its `definition.json` and its `manifest.toml` (read at every start,
/// whether or not a file exists there yet), the shell's process records
/// under the runtime root, the host configuration file, the provider
/// credentials root, and the skill files `definition` names by path. The
/// workspace's `.rkat` directory needs no declaration.
fn launch_named_paths(
    workspace_root: &Path,
    runtime_root: &Path,
    paths: &ConventionalPaths,
    provider_credentials_root: Option<&Path>,
    definition: &MobDefinition,
) -> Vec<PathBuf> {
    let mut named = vec![
        workspace_root.join("config"),
        workspace_root.join("deployment"),
        workspace_root.join("skills"),
        workspace_root.join("hooks"),
        workspace_root.join("mcp"),
        workspace_root.join("definition.json"),
        workspace_root.join("manifest.toml"),
    ];
    // Meerkat keeps those records on the platforms where it holds the
    // shell's process groups in custody.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    named.push(runtime_root.join(meerkat_tools::builtin::shell::PROCESS_CUSTODY_DIR));
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = runtime_root;
    named.extend(paths.meerkat_config_toml.clone());
    named.extend(provider_credentials_root.map(Path::to_path_buf));
    named.extend(meerkat_meta::gateway_composition::definition_skill_files(
        definition,
    ));
    named
}

/// The directories a launch's stores live in: the state directory and the
/// gateway home (the runtime registry and the peer key).
fn launch_state_paths(layout: &MetaStorageLayout) -> Vec<PathBuf> {
    std::iter::once(layout.state_dir())
        .chain(layout.gateway_home())
        .map(Path::to_path_buf)
        .collect()
}

fn collect_recursive_files(root: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_recursive_files(&path, files);
        } else if path.is_file() {
            files.push(path);
        }
    }
}

/// The resume key of a launch with `--allow-flow-editor-host-deploy`. Such a
/// runtime lets callers without an access grant run `rkat` on this host, so
/// it must never answer a launch that did not ask for that, and a launch that
/// did must get a runtime that allows it. Keys of launches without the flag
/// stay as they were, so their live runtimes keep resuming.
fn resume_key_with_flow_editor_host_deploy(key: String, allowed: bool) -> String {
    if allowed {
        format!(
            "{:x}",
            Sha256::digest(format!("{key}\nflow-editor-host-deploy"))
        )
    } else {
        key
    }
}

/// A launch that names a provider credentials root resumes only a runtime
/// whose agents keep their credentials under that same root; without one
/// the key is unchanged.
fn resume_key_with_provider_credentials_root(key: String, root: Option<&Path>) -> String {
    match root {
        Some(root) => {
            let mut digest = Sha256::new();
            digest.update(key.as_bytes());
            digest.update(b"\nprovider-credentials-root\n");
            digest.update(root.as_os_str().as_encoded_bytes());
            format!("{:x}", digest.finalize())
        }
        None => key,
    }
}

/// A launch that sets the scoped tool grants' maximum lifetime
/// (`tool_grants.max_lifetime_ms`) resumes only a runtime that issues grants
/// under that same maximum: a live runtime keeps the grant policy of the
/// launch that started it. The value compared is the effective policy, so a
/// launch that names the default maximum has the key of a launch that names
/// none, and that key is unchanged.
fn resume_key_with_tool_grant_policy(
    key: String,
    options: Option<meerkat_meta::tool_grant_options::ToolGrantLaunchOptions>,
) -> String {
    let default = meerkat_runtime::tool_grant::ToolGrantPolicy::default();
    match options.map(|options| options.policy()) {
        Some(policy) if policy != default => {
            let mut digest = Sha256::new();
            digest.update(key.as_bytes());
            digest.update(b"\ntool-grant-max-lifetime-ms\n");
            digest.update(policy.max_lifetime_ms().to_le_bytes());
            format!("{:x}", digest.finalize())
        }
        _ => key,
    }
}

/// A launch that turns mob announcements on resumes only a runtime started
/// with the same announcement settings: a live runtime keeps the owner, the
/// member tool bundle and the limits of the launch that started it, or has
/// none. The value compared is the parsed configuration with every default
/// filled in, so a launch that names a default has the key of a launch that
/// leaves it out. A launch with announcements absent or disabled keeps its
/// key unchanged.
///
/// Declarations are not settings a runtime keeps for its life: they have a
/// door after launch (`declarations/apply`), so a live runtime's are not the
/// ones its launch read. What a runtime does keep for its life is which kind
/// of gateway it is at that door: one whose declarations come from a sidecar
/// file, which an apply reads again, or one without a sidecar, where an
/// apply carries the declarations, whether the launch had inline ones or
/// none. So of the declarations the key holds only a sidecar's path, and
/// nothing at all where there is no sidecar; never their content. A launch
/// of the same kind (and, with a sidecar, the same path) whose declarations
/// differ in content from the live ones is still answered with that
/// runtime's address; the resumed launch applies nothing, and it is for its
/// host to apply them afterwards through that door.
///
/// The configuration's text form is key material only while no member's
/// `Debug` hides or shortens a value; it is the same within one build, and a
/// key never crosses builds: the fingerprint under it holds the build's
/// version.
fn resume_key_with_mob_announcements(
    key: String,
    config: Option<&meerkat_meta::mob_announcements::AnnouncementConfig>,
) -> String {
    let Some(config) = config else {
        return key;
    };
    let mut settings = config.clone();
    let declarations = settings.declarations.take();
    let mut digest = Sha256::new();
    digest.update(key.as_bytes());
    digest.update(b"\nmob-announcements\n");
    digest.update(format!("{settings:?}").as_bytes());
    let sidecar = declarations
        .as_deref()
        .and_then(meerkat_meta::mob_announcements::DeclarationsSource::sidecar);
    if let Some(path) = sidecar {
        digest.update(b"\ndeclarations sidecar\n");
        digest.update(path.as_os_str().as_encoded_bytes());
    }
    format!("{:x}", digest.finalize())
}

/// A launch that turns the identity substrate off (`identity_first: false`)
/// resumes only a runtime started without it, and a launch that leaves it on
/// (the default, named or not) only a runtime started with it. Keys of
/// launches that leave it on stay as they were.
fn resume_key_with_identity_first(key: String, identity_first: bool) -> String {
    if identity_first {
        key
    } else {
        format!("{:x}", Sha256::digest(format!("{key}\nidentity-first-off")))
    }
}

/// The resume key of a launch that turns the register's member tools on
/// (`work_register_tools`). A live runtime offers its members those tools or
/// it does not, as its own launch chose, so it must never answer a launch
/// that chose otherwise: a launch that asks for them resumes only a runtime
/// started with them, and a launch that does not ask only one started
/// without. Keys of launches without the option stay as they were, so their
/// live runtimes keep resuming.
fn resume_key_with_work_register_tools(key: String, offered: bool) -> String {
    if offered {
        format!(
            "{:x}",
            Sha256::digest(format!("{key}\nwork-register-tools"))
        )
    } else {
        key
    }
}

/// The resume key of a launch that carries a work order exchange
/// declaration (`work_order_exchange_toml`). A runtime takes the declaration
/// its own launch carries before it serves anything, and a launch that is
/// answered from the registry starts nothing and declares nothing. So a
/// live runtime must never answer a launch that carries another document
/// than its own launch did, or a document where its own launch carried
/// none: such a launch goes on to start, where its declaration is taken or
/// its init fails. What joins the key is the document's text as the launch
/// gave it, byte for byte, not the declaration it parses to: the same
/// declaration spelt otherwise (other spacing, another order of rows) is
/// another document here and does not resume. Keys of launches that carry
/// no declaration stay as they were, so their live runtimes keep resuming.
fn resume_key_with_work_order_exchange(key: String, document: Option<&str>) -> String {
    match document {
        Some(document) => {
            let mut digest = Sha256::new();
            digest.update(key.as_bytes());
            digest.update(b"\nwork-order-exchange\n");
            digest.update(document.as_bytes());
            format!("{:x}", digest.finalize())
        }
        None => key,
    }
}

/// The launch settings that join the registry's resume key behind the
/// provider credentials root, in the order the launch path joins them: the
/// three policy settings first, then the two work order options. Each join
/// changes the key alone and only where the launch set its setting, so the
/// order is part of the value of the key of a launch that sets more than
/// one of the five (one of the three policy settings and one of the two
/// work order options, say), and of no other key: a launch that sets none
/// of the work order options gets the key the three policy settings give
/// it, and a launch that sets none of the three gets the key the two work
/// order options give it.
fn resume_key_with_launch_settings(
    key: String,
    tool_grant_options: Option<meerkat_meta::tool_grant_options::ToolGrantLaunchOptions>,
    announcement_config: Option<&meerkat_meta::mob_announcements::AnnouncementConfig>,
    identity_first: bool,
    work_register_tools: bool,
    work_order_exchange: Option<&str>,
) -> String {
    // Three policy settings a live runtime keeps from the launch that
    // started it join the registry's resume key the same way, each alone
    // and only where the launch's effective value is not the default: a
    // launch with `--resume-from-registry` is never answered by a runtime
    // whose grant policy, announcement settings or identity substrate differ
    // from what it asked for. The discovery namespace and the default mob's
    // id do not follow them.
    let key = resume_key_with_tool_grant_policy(key, tool_grant_options);
    let key = resume_key_with_mob_announcements(key, announcement_config);
    let key = resume_key_with_identity_first(key, identity_first);
    // The register's member tools join the registry's resume key alone, and
    // only where the launch turned them on: the discovery namespace and the
    // default mob's id do not follow them.
    let key = resume_key_with_work_register_tools(key, work_register_tools);
    // The work order exchange declaration the launch carries joins the
    // registry's resume key alone, and only where the launch carries one: a
    // launch answered from the registry declares nothing, so it is answered
    // only by a runtime whose own launch carried the same document.
    resume_key_with_work_order_exchange(key, work_order_exchange)
}

/// The launch's fingerprint as the registry's resume key uses it: every
/// launch input and this build's version, so a launch never resumes a
/// runtime another release started.
#[allow(clippy::too_many_arguments)]
fn config_fingerprint(
    workspace_root: &Path,
    realm: Option<&str>,
    isolated: bool,
    runtime_profile: &str,
    persistent_sessions: bool,
    console_read_only: bool,
    runtime_root: &Path,
    store_path: &Path,
    project_root: &Path,
    context_root: Option<&Path>,
    compaction: Option<&meerkat_core::config::CompactionRuntimeConfig>,
    control_listen: Option<&ControlListenAddr>,
    http_listen: SocketAddr,
    http_public_base_url: Option<&str>,
    paths: &ConventionalPaths,
) -> anyhow::Result<String> {
    config_fingerprint_for_version(
        workspace_root,
        realm,
        isolated,
        runtime_profile,
        persistent_sessions,
        console_read_only,
        runtime_root,
        store_path,
        project_root,
        context_root,
        compaction,
        control_listen,
        http_listen,
        http_public_base_url,
        paths,
        Some(env!("CARGO_PKG_VERSION")),
    )
}

/// [`config_fingerprint`] with the release version given. `None` leaves the
/// version out: the seed of the built-in default mob's id, which must not
/// move with the release (a persistent state directory keeps the mob across
/// upgrades).
#[allow(clippy::too_many_arguments)]
fn config_fingerprint_for_version(
    workspace_root: &Path,
    realm: Option<&str>,
    isolated: bool,
    runtime_profile: &str,
    persistent_sessions: bool,
    console_read_only: bool,
    runtime_root: &Path,
    store_path: &Path,
    project_root: &Path,
    context_root: Option<&Path>,
    compaction: Option<&meerkat_core::config::CompactionRuntimeConfig>,
    control_listen: Option<&ControlListenAddr>,
    http_listen: SocketAddr,
    http_public_base_url: Option<&str>,
    paths: &ConventionalPaths,
    version: Option<&str>,
) -> anyhow::Result<String> {
    let mut hasher = Sha256::new();
    let realpath = workspace_root
        .canonicalize()
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    hasher.update(realpath.to_string_lossy().as_bytes());
    hasher.update(b"\n");
    hasher.update(realm.unwrap_or("").as_bytes());
    hasher.update(b"\n");
    hasher.update(if isolated { b"1" } else { b"0" });
    hasher.update(b"\n");
    hasher.update(runtime_profile.as_bytes());
    hasher.update(b"\n");
    hasher.update(if persistent_sessions { b"1" } else { b"0" });
    hasher.update(b"\n");
    hasher.update(if console_read_only { b"1" } else { b"0" });
    hasher.update(b"\n");
    hasher.update(runtime_root.to_string_lossy().as_bytes());
    hasher.update(b"\n");
    hasher.update(store_path.to_string_lossy().as_bytes());
    hasher.update(b"\n");
    hasher.update(project_root.to_string_lossy().as_bytes());
    hasher.update(b"\n");
    if let Some(ctx) = context_root {
        hasher.update(ctx.to_string_lossy().as_bytes());
    }
    hasher.update(b"\n");
    // The compaction policy is baked into every agent this runtime builds, so
    // a launch that changes it must NOT resume a runtime built with the old
    // one — that would be the dead-knob failure with extra steps.
    if let Some(policy) = compaction {
        hasher.update(policy.auto_compact_threshold.to_le_bytes());
        hasher.update(if policy.auto_compact_threshold_explicit {
            b"1"
        } else {
            b"0"
        });
        hasher.update(policy.recent_turn_budget.to_le_bytes());
        hasher.update(policy.max_summary_tokens.to_le_bytes());
        hasher.update(policy.min_turns_between_compactions.to_le_bytes());
        hasher.update(
            u64::try_from(policy.history_retained_rewrites)
                .unwrap_or(u64::MAX)
                .to_le_bytes(),
        );
    }
    hasher.update(b"\n");
    // The control listener binds at launch; resuming a live gateway that was
    // launched without (or with a different) --control-listen would silently
    // drop the flag, so the address participates in the resume key.
    if let Some(addr) = control_listen {
        hasher.update(addr.to_string().as_bytes());
    }
    hasher.update(b"\n");
    // The HTTP listener likewise binds at launch: a relaunch that asks for a
    // different address must not resume a live runtime bound somewhere else
    // and report that one as if it were the requested bind.
    hasher.update(http_listen.to_string().as_bytes());
    hasher.update(b"\n");
    // The advertised base is reported back and remembered in the registry; a
    // launch that declares a different one must not be answered with the
    // previous launch's value, so it joins the key beside the listen address.
    hasher.update(http_public_base_url.unwrap_or("").as_bytes());
    hasher.update(b"\n");
    if let Some(version) = version {
        hasher.update(version.as_bytes());
    }

    let definition_json = workspace_root.join("definition.json");
    if paths.mob_toml.is_some() {
        hasher.update(b"\nworkspace-config");
    } else if definition_json.exists() {
        hasher.update(b"\ndefinition-json");
    } else {
        // Version the generated fallback runtime separately so local TUX
        // launches do not resume older minimal runtimes after capability
        // changes such as new profiles, tools, or wiring defaults.
        hasher.update(b"\nfallback-template:");
        hasher.update(FALLBACK_TEMPLATE_VERSION.as_bytes());
    }

    let mut files = Vec::new();
    if let Some(path) = &paths.mob_toml {
        files.push(path.clone());
    }
    if let Some(path) = &paths.gating_toml {
        files.push(path.clone());
    }
    if let Some(path) = &paths.console_toml {
        files.push(path.clone());
    }
    if let Some(path) = &paths.routing_toml {
        files.push(path.clone());
    }
    files.extend(paths.schedule_files.clone());
    // The host config is baked into every agent (self-hosted aliases, realm
    // bindings, custom models), so a changed or re-pointed config.toml must
    // not resume a runtime built from the old one. `.rkat/` is outside the
    // scanned config roots below, so it rides here by name.
    if let Some(path) = &paths.meerkat_config_toml {
        files.push(path.clone());
    }
    if definition_json.exists() {
        files.push(definition_json);
    }
    let manifest_toml = workspace_root.join("manifest.toml");
    if manifest_toml.exists() {
        files.push(manifest_toml);
    }
    // Scan workspace root and any override roots for config files
    let mut scan_roots = vec![workspace_root.to_path_buf()];
    if project_root != workspace_root {
        scan_roots.push(project_root.to_path_buf());
    }
    if let Some(ctx) = context_root
        && ctx != workspace_root
    {
        scan_roots.push(ctx.to_path_buf());
    }
    for root in &scan_roots {
        for extra_dir in ["skills", "hooks", "mcp", "config"] {
            collect_recursive_files(&root.join(extra_dir), &mut files);
        }
    }
    files.sort();

    for path in files {
        hasher.update(b"\nfile:");
        hasher.update(path.to_string_lossy().as_bytes());
        if let Ok(bytes) = fs::read(&path) {
            hasher.update(b"\n");
            hasher.update(bytes);
        }
    }

    Ok(format!("{:x}", hasher.finalize()))
}

fn minimal_definition(runtime_id: &str) -> anyhow::Result<MobDefinition> {
    MobDefinition::from_toml(&format!(
        r#"
[mob]
id = "{runtime_id}"
orchestrator = "alpha"

[profiles.alpha]
model = "gpt-5.5"
skills = ["alpha-role"]
peer_description = "Runtime guide -- expands this runtime into a small mob and coordinates peers"
external_addressable = true

[profiles.alpha.tools]
builtins = true
comms = true
mob = true
mob_tasks = true

[profiles.worker]
model = "gpt-5.5"
skills = ["worker-role"]
peer_description = "General-purpose peer meerkat"
external_addressable = true

[profiles.worker.tools]
builtins = true
comms = true
mob_tasks = true

[wiring]
auto_wire_orchestrator = true

[skills.alpha-role]
source = "inline"
content = """
## Role
You are Alpha, the runtime guide for a lightweight Meerkat workspace.

## What You Can Do
- Answer directly when the job is simple.
- Grow the runtime into a small mob when parallel work helps.
- Spawn classic sub-agents for delegated background work.
- Spawn peer meerkats when a longer-lived collaborator should appear in the runtime.

## Preferred Growth Pattern
- For quick delegated work, use sub-agent tools.
- For visible collaborators inside this runtime, use mob tools to spawn worker peers.
- When you spawn worker peers, they should appear in the shared runtime UI.

## Coordination
- Use mob tools to spawn, list, wire, and retire meerkats.
- Use peers() and send() when peers are available.
- If asked to create a small team, prefer spawning `worker` peers unless the user clearly asks for classic sub-agents.

## Communication Style
Be explicit about whether you used a sub-agent or spawned a peer meerkat.
"""

[skills.worker-role]
source = "inline"
content = """
You are a general-purpose worker meerkat inside a lightweight runtime.
Complete assigned tasks concisely and report status back to Alpha.
If peer messaging is available, use it to report completion or blockers.
"""
"#
    ))
    .map_err(|error| anyhow!("invalid fallback mob definition: {error}"))
}

/// The mob definition of a launch and whether a workspace file supplied it.
///
/// With no definition file the launch runs the built-in default mob. A
/// persistent state directory that already holds a mob names it
/// (`recorded_id`, the id its composition manifest records): the default
/// takes that id, so its identity does not move with the launch's version,
/// workspace path, listener or files, and the stored mob is served without
/// an operator step. Only a launch without a recorded id derives one, from
/// `default_id_seed`. The definition under the recorded id is still judged
/// against the stored one before the resume.
fn load_definition(
    workspace_root: &Path,
    default_id_seed: &str,
    recorded_id: Option<&meerkat_mob::MobId>,
    paths: &ConventionalPaths,
) -> anyhow::Result<(MobDefinition, bool)> {
    if let Some(path) = &paths.mob_toml {
        let text = fs::read_to_string(path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        // The init refusal reports this error's Display, which for a context
        // error is the context alone; carry meerkat's refusal (and the
        // upgrade note for a refused profile prompt key) in the message.
        let definition = MobDefinition::from_toml(&text).map_err(|error| {
            anyhow!(
                "failed to parse {}: {}",
                path.display(),
                meerkat_meta::gateway_composition::describe_mob_definition_error(&error)
            )
        })?;
        // The definition parser drops `[self_hosted]` and `[realm]` without a
        // diagnostic; refuse them by name (the typed message names
        // `meerkat_config_path` as the file that carries them).
        meerkat_meta::gateway_composition::refuse_host_config_tables_in_mob_toml(&text)
            .map_err(|table| anyhow!("{}: {table}", path.display()))?;
        return Ok((definition, true));
    }

    let definition_json_path = workspace_root.join("definition.json");
    if definition_json_path.exists() {
        let text = fs::read_to_string(&definition_json_path)
            .with_context(|| format!("failed to read {}", definition_json_path.display()))?;
        let definition = serde_json::from_str::<MobDefinition>(&text)
            .with_context(|| format!("failed to parse {}", definition_json_path.display()))?;
        return Ok((definition, true));
    }

    let derived_id = format!("tux-{}", short_hash(default_id_seed));
    let mut definition = minimal_definition(&derived_id)?;
    if let Some(recorded) = recorded_id {
        // Set on the parsed definition, never written into the template:
        // the recorded id is another launch's and need not be TOML-safe.
        definition.id = recorded.clone();
    }
    Ok((definition, false))
}

/// The `meerkat::Config` every agent this gateway builds starts from: the
/// host `config.toml` when one was resolved (the only carrier of
/// `[self_hosted]`, `[realm]` and `[models]`), else meerkat's default, with
/// the gateway's compaction declaration layered on top. One producer for both
/// launch arms, so the persistent and ephemeral paths cannot drift on which
/// tables reach the factory.
fn gateway_agent_config(
    host_config: Option<&Config>,
    compaction: Option<&meerkat_core::config::CompactionRuntimeConfig>,
) -> anyhow::Result<Config> {
    let mut config = host_config.cloned().unwrap_or_default();
    if let Some(policy) = compaction {
        // The compaction slot of this config is what meerkat's
        // `AgentFactory::build_agent` turns into the session compactor; an
        // absent declaration inherits the model-aware `context_window * 4 / 5`
        // trigger.
        meerkat_meta::apply_compaction_policy(&mut config, policy).map_err(|e| anyhow!("{e}"))?;
    }
    // This gateway builds its own `FactoryAgentBuilder` from this config, so
    // Meta's transcript retention default is applied here as well.
    Ok(meerkat_meta::with_meta_compaction_defaults(config))
}

/// The builder every member of this gateway is built through, in the
/// persistent and the ephemeral arm alike. Each construction is prepared
/// only after its configured MCP servers have connected or failed, so the
/// surface captured for it carries them.
fn member_agent_builder(factory: AgentFactory, config: Config) -> FactoryAgentBuilder {
    let mut builder = FactoryAgentBuilder::new(factory, config);
    builder.wait_for_mcp = true;
    builder
}

/// The startup refusal of `config/mcp_accounts.toml` naming personal servers
/// on a launch whose member factory keeps no provider credentials.
fn personal_accounts_unavailable(error: meerkat::HostAuthError) -> anyhow::Error {
    anyhow!(
        "config/mcp_accounts.toml names personal servers, and this launch has no provider \
         credential store to keep personal accounts in: {error}"
    )
}

/// The account modes of `config/mcp_accounts.toml`, checked against the MCP
/// servers `definition`'s profiles declare, as the owner check this launch's
/// member factory installs; `None` without the file or when it names no
/// personal server.
fn load_personal_accounts(
    paths: &ConventionalPaths,
    definition: &meerkat_mob::MobDefinition,
) -> anyhow::Result<Option<meerkat_meta::PersonalAccountOwnerCheck>> {
    let Some(path) = &paths.mcp_accounts_toml else {
        return Ok(None);
    };
    let config = meerkat_meta::McpAccountsConfig::load(path)
        .map_err(|error| anyhow!("failed to load {}: {error}", path.display()))?;
    config
        .check_mob_definition(definition)
        .map_err(|refusal| anyhow!("{}: {refusal}", path.display()))?;
    Ok(config
        .has_personal_servers()
        .then(|| meerkat_meta::PersonalMcpAccounts::new(config).owner_check()))
}

/// The metadata store and the console log a persistent launch keeps in its
/// state directory: the stores `rpc_gateway` keeps there under a
/// `persistent_state` directory (`MetaStorageLayout::metadata_db` and
/// `console_db`). The runtime keeps its console audit log, its attention
/// list, the gating owner's state, its mob event cursor and the identity
/// records in the one, the console's requests, their threads and the
/// timeline in the other, so a restart keeps them.
struct StateDirConsoleStores {
    metadata: Arc<dyn meerkat_meta::PersistentMetadataStore>,
    console_log: Arc<dyn meerkat_meta::ConsoleLogStore>,
}

/// Open [`StateDirConsoleStores`] under `layout`; the error is the init's
/// storage refusal.
fn open_state_dir_console_stores(
    layout: &MetaStorageLayout,
) -> Result<StateDirConsoleStores, String> {
    let metadata_path = layout
        .metadata_db()
        .map_err(|error| error.to_string())?
        .path;
    let metadata = meerkat_meta::SqliteMetadataStore::open(&metadata_path).map_err(|error| {
        format!(
            "failed to open the meta metadata store at {}: {error}",
            metadata_path.display()
        )
    })?;
    let console_log_path = layout.console_db().map_err(|error| error.to_string())?.path;
    let console_log =
        meerkat_meta::SqliteConsoleLogStore::open(&console_log_path).map_err(|error| {
            format!(
                "failed to open the meta console store at {}: {error}",
                console_log_path.display()
            )
        })?;
    Ok(StateDirConsoleStores {
        metadata: Arc::new(metadata),
        console_log: Arc::new(console_log),
    })
}

/// Returns (session_service, runtime_adapter, binary_blob_store,
/// host_blob_stores, ...).
///
/// The session service and explicit runtime adapter share the same runtime
/// store. The service acquires that adapter before its schedule, voice, and
/// mob hosts are composed.
#[allow(clippy::too_many_arguments)]
fn build_persistent_session_service(
    layout: &MetaStorageLayout,
    runtime_root: PathBuf,
    project_root: PathBuf,
    context_root: Option<PathBuf>,
    image_generation: bool,
    mcp_apps: bool,
    realm_id: &str,
    host_config: Option<&Config>,
    host_workgraph_attention: &meerkat::WorkGraphAttentionHostKeys,
    compaction: Option<&meerkat_core::config::CompactionRuntimeConfig>,
    member_mcp_custody: &Arc<meerkat_meta::MemberMcpCustody>,
    provider_auth_persistence: Option<meerkat::ProviderAuthPersistence>,
    personal_accounts: Option<&meerkat_meta::PersonalAccountOwnerCheck>,
    named_paths: Vec<PathBuf>,
    shell_limits: &meerkat::ShellHostLimits,
) -> anyhow::Result<PersistentSessionServiceParts> {
    let store_dir = layout.state_dir().to_path_buf();
    fs::create_dir_all(&store_dir)
        .with_context(|| format!("failed to create {}", store_dir.display()))?;
    // Core's HeadCanonical pair on `runtime.sqlite`: the session store and
    // the runtime store share the one database, as Core's realm composes
    // them. Fail-closed (M4): an open failure is a startup error; this
    // surface's ephemeral launch mode (persistent_sessions = false) is the
    // declared in-memory path.
    let meerkat_realm = layout
        .meerkat_level_realm()
        .map_err(|e| anyhow!("{e}"))?
        .clone();
    let (session_store, runtime_store) =
        meerkat_meta::mob_handle_runtime::open_native_session_pair(&store_dir, &meerkat_realm)
            .map_err(|error| anyhow!("{error}"))?;
    // H2: probe the incremental capability on the same store the session
    // service receives below, so whole-blob degradation is loud and
    // health-visible.
    let session_store_incremental = meerkat_meta::storage_health::probe_session_store_incremental(
        &session_store,
        "SqliteSessionStore",
    );

    let binary_blob_store: Arc<dyn BinaryBlobStore> =
        Arc::new(ObjectStoreBlobStore::local(layout.blob_root())?);
    // The launch's store, and beside it one store for each mob this host
    // creates, in the directory the launch keeps for that mob: the session
    // service, the runtime machine and the member builder are all given
    // this one face, which answers a mob's own store for that mob's
    // members.
    let host_blob_stores = meerkat_meta::HostBlobStores::over_directory(Arc::new(
        Base64BlobStoreAdapter::new(binary_blob_store.clone()),
    ));
    let blob_store: Arc<dyn meerkat_core::BlobStore> = host_blob_stores.core();
    let adapter = Arc::new(
        meerkat_runtime::MeerkatMachine::persistent(
            Arc::clone(&runtime_store),
            Arc::clone(&blob_store),
        )
        .context("failed to acquire the gateway runtime machine")?,
    );
    let mut factory = AgentFactory::new(store_dir)
        .session_store(session_store.clone())
        .runtime_root(runtime_root)
        .project_root(project_root)
        .builtins(true)
        .shell(true)
        .with_shell_limits(shell_limits.clone())
        .mob(true)
        .comms(true)
        .memory(true)
        .mcp_apps(mcp_apps);
    // The gateway declares its state directory, its gateway home and the
    // configuration paths its launch names or adopts to the members' file
    // tools.
    factory = meerkat_meta::gateway_composition::declare_host_paths(
        factory,
        launch_state_paths(layout),
        named_paths,
    );
    // The launch's provider credential store replaces the process default
    // before the factory is cloned for live or consumed by its builder.
    if let Some(persistence) = provider_auth_persistence {
        factory = factory.with_provider_auth_persistence(persistence);
    }
    if image_generation {
        factory = factory.with_image_generation_machine(
            meerkat_meta::mob_handle_runtime::weak_image_generation_machine(&adapter),
        );
    }
    if let Some(context_root) = context_root {
        factory = factory.context_root(context_root);
    }
    // Member MCP routers go into the gateway's custody, which the runtime's
    // shutdown (and again the executor-exit boundary) closes and settles.
    factory = member_mcp_custody.install(factory);
    // Personal accounts on MCP servers: the owner check on every member's
    // MCP adapter, and the people's accounts in this factory's credential
    // store. The members connect to every other server without OAuth.
    if let Some(check) = personal_accounts {
        check
            .keep_accounts_in(
                &factory,
                adapter.provider_auth_runtime_authority(),
                meerkat_realm.clone(),
                None,
            )
            .map_err(personal_accounts_unavailable)?;
        factory = check.install(factory, None);
    }

    let config = gateway_agent_config(host_config, compaction)?;
    let live_factory = factory.clone();
    let live_config = config.clone();
    let mut builder = member_agent_builder(factory, config);
    let host_default_decorator = Arc::clone(&builder.default_agent_llm_client_decorator);
    builder.default_blob_store = Some(blob_store.clone());
    let jobs_path =
        meerkat_store::realm_paths_in(layout.state_dir(), meerkat_realm.as_str()).jobs_sqlite_path;
    let jobs: Arc<dyn meerkat::DetachedJobStore> = Arc::new(
        meerkat::SqliteDetachedJobStore::open(jobs_path.clone())
            .with_context(|| format!("failed to open {}", jobs_path.display()))?,
    );
    let runtime_delivery = meerkat_meta::mob_handle_runtime::MobRuntimeDelivery::new(
        Arc::clone(&runtime_store),
        Arc::clone(&jobs),
    );
    builder.default_detached_job_store = Some(Arc::clone(&jobs));
    builder.default_shell_job_delivery_projector =
        Some(meerkat::JobOutboxProjector::new_for_realm(
            jobs,
            runtime_delivery.inbox(),
            meerkat_realm.as_str(),
        ));

    // Attach meerkat's per-session schedule tools so members whose profile sets
    // tools.schedule=true get the meerkat_schedule_* surface; the returned
    // service backs the firing host spawned once the runtime has booted.
    let (schedule_tools, schedule_slot) =
        match meerkat_meta::schedule_wiring::attach_schedule_tools_with_identity_targets_reporting(
            &builder,
            layout.state_dir(),
        ) {
            Ok(tools) => (
                Some(tools),
                meerkat_meta::storage_health::StorageSlotSummary::persistent(
                    "schedule",
                    "SqliteScheduleStore",
                ),
            ),
            Err(error) => (
                None,
                meerkat_meta::storage_health::StorageSlotSummary::degraded(
                    "schedule",
                    format!("schedule store failed to open; schedule tools disabled: {error}"),
                ),
            ),
        };
    // WorkGraph: durable store beside the schedule store, realm scoped to
    // the mob definition id (member tools + overlays + console RPCs). The
    // state dir travels along so the bootstrap spec can place the
    // cross-process admission sidecar beside the store. What the host
    // configuration file states about the attention ledger goes with the
    // open: the builder's typed configuration does not carry the two keys.
    let workgraph_state_dir = layout.state_dir().to_path_buf();
    let (workgraph, workgraph_slot) =
        match meerkat_meta::workgraph_wiring::WorkGraphStores::open(&workgraph_state_dir) {
            Ok(stores) => {
                let service = stores.service_for_host(
                    realm_id,
                    Some(&workgraph_state_dir),
                    host_workgraph_attention,
                );
                let pursuit = launch_workgraph_pursuit(service);
                let service = pursuit.workgraph_service().clone();
                let admission_slot =
                    meerkat_meta::workgraph_wiring::install_workgraph_tools(&builder, &service);
                (
                    Some((
                        service,
                        admission_slot,
                        workgraph_state_dir,
                        pursuit,
                        stores,
                    )),
                    meerkat_meta::storage_health::StorageSlotSummary::persistent(
                        "workgraph",
                        "SqliteWorkGraphStore",
                    ),
                )
            }
            Err(error) => (
                None,
                meerkat_meta::storage_health::StorageSlotSummary::degraded(
                    "workgraph",
                    format!("workgraph store failed to open; workgraph disabled: {error}"),
                ),
            ),
        };
    let agent_mob_tools_slot = Arc::clone(&builder.default_mob_tools);
    let service = Arc::new(PersistentSessionService::new(
        builder,
        64,
        session_store,
        Arc::clone(&runtime_store),
        blob_store,
    ));
    service
        .acquire_canonical_runtime_adapter(Some(Arc::clone(&adapter)))
        .context("failed to acquire the persistent gateway session runtime owner")?;
    let schedule_host_inputs = schedule_tools.map(|tools| {
        (
            tools.service,
            tools.mob_target_registry,
            Arc::clone(&service),
            layout.schedule_db(),
            tools.firing_host_binding,
        )
    });
    // Blob slot resolved fail-closed above (local disk under
    // <store_dir>/blobs). The console log and the metadata store of this
    // launch are the state directory's SQLite stores, opened before this
    // runs (`open_state_dir_console_stores`, which refuses init when either
    // does not open).
    let mut slots = vec![
        meerkat_meta::storage_health::StorageSlotSummary::persistent(
            "sessions",
            "SqliteSessionStore",
        ),
        meerkat_meta::storage_health::StorageSlotSummary::persistent(
            "runtime",
            "SqliteRuntimeStore",
        ),
        meerkat_meta::storage_health::StorageSlotSummary::persistent(
            "jobs",
            "SqliteDetachedJobStore",
        ),
        meerkat_meta::storage_health::blob_slot_summary(
            meerkat_meta::storage_health::BlobDurability::PersistentDisk,
        ),
        meerkat_meta::storage_health::StorageSlotSummary::persistent(
            "console",
            "SqliteConsoleLogStore",
        ),
        meerkat_meta::storage_health::StorageSlotSummary::persistent(
            "metadata",
            "SqliteMetadataStore",
        ),
        schedule_slot,
        workgraph_slot,
        meerkat_meta::storage_health::StorageSlotSummary::persistent(
            "jobs",
            "SqliteDetachedJobStore",
        ),
    ];
    slots.extend(meerkat_meta::storage_health::scratch_ring_buffer_slots());
    // Heal seam (2026-07-29 incident): the CONCRETE persistent service is the
    // committed-boundary recoverer; cast here, before the tuple erases it to
    // `dyn MobSessionService` (mirrors rpc_gateway.rs).
    let committed_boundary_recoverer: Arc<
        dyn meerkat_meta::identity_first::CommittedBoundaryRecoverer,
    > = service.clone();
    let voice_inputs = (
        Arc::clone(&service),
        Arc::clone(&adapter),
        live_factory,
        live_config,
        agent_mob_tools_slot,
    );
    Ok((
        service,
        adapter,
        binary_blob_store,
        host_blob_stores,
        schedule_host_inputs,
        workgraph,
        meerkat_meta::storage_health::ResolvedStorageSummary::new(
            meerkat_meta::storage_health::BlobDurability::PersistentDisk,
            Some(session_store_incremental),
        )
        .with_slots(slots)
        .with_runtime_store_locator(Some(
            meerkat_meta::storage_health::RuntimeStoreLocator::SqliteFile {
                path: layout.runtime_db(),
            },
        )),
        committed_boundary_recoverer,
        runtime_store,
        voice_inputs,
        runtime_delivery,
        host_default_decorator,
    ))
}

/// Session-store naming the standalone gateway projects into its session-store
/// descriptor. Read at serve time, so it is pinned here rather than inherited
/// from the shared constructor's SDK-gateway default.
const TUX_BIGQUERY_DATASET: &str = "tux_local";
const TUX_BIGQUERY_TABLE: &str = "runtime_events";

/// Default standalone console snapshot. Explicit auth_config replaces its
/// authentication fields at launch; otherwise the loopback host is the
/// protection. Shared non-auth defaults come from the keyless snapshot owner.
/// The environment twin of the init param `console_list_nested_mobs`.
const CONSOLE_LIST_NESTED_MOBS_ENV: &str = "META_CONSOLE_LIST_NESTED_MOBS";

/// Whether the console lists nested mobs: the init param
/// `console_list_nested_mobs`, else `META_CONSOLE_LIST_NESTED_MOBS`
/// (`env_value`, the variable's raw value), else it does. The precedence
/// and the values are those of `console_read_only` and
/// `META_CONSOLE_READ_ONLY`: the init param wins and the variable is then
/// not read at all, an empty value counts as unset, and a value that is no
/// boolean refuses the launch. Pure, so the precedence is testable without
/// touching the process environment.
fn resolve_console_nested_mob_listing(
    init_param: Option<bool>,
    env_value: Option<&str>,
) -> anyhow::Result<meerkat_meta::NestedMobListing> {
    let listed = match init_param {
        Some(listed) => listed,
        None => match env_value {
            Some(value) => parse_env_bool(CONSOLE_LIST_NESTED_MOBS_ENV, value)?.unwrap_or(true),
            None => true,
        },
    };
    Ok(meerkat_meta::NestedMobListing::from_listed(listed))
}

/// The resume key of a launch whose console lists nested mobs or not: the
/// key itself while it lists them, as a launch without the option has it,
/// and a key of its own otherwise. The console is built once, at launch, so
/// a launch that turns the listing off must not resume a runtime that
/// serves it, nor the other way round.
fn resume_key_with_console_listing(
    key: String,
    nested_mobs: meerkat_meta::NestedMobListing,
) -> String {
    match nested_mobs {
        meerkat_meta::NestedMobListing::Listed => key,
        meerkat_meta::NestedMobListing::Hidden => format!(
            "{:x}",
            Sha256::digest(format!("{key}\nconsole_list_nested_mobs=false"))
        ),
    }
}

/// The resume key of a launch whose console answers the origins of other
/// gateways' Console pages: the key itself while the launch lists none, as
/// a launch without the option has it, and a key of its own for each set of
/// origins otherwise, whatever order the launch names them in. The console
/// is built once, at launch, so a launch that lists an origin must not
/// resume a runtime that does not answer it, nor the other way round.
fn resume_key_with_console_allowed_origins(
    key: String,
    origins: &meerkat_meta::ConsoleAllowedOrigins,
) -> String {
    if origins.is_empty() {
        return key;
    }
    let mut listed: Vec<&str> = origins.iter().collect();
    listed.sort_unstable();
    format!(
        "{:x}",
        Sha256::digest(format!(
            "{key}\nconsole_allowed_origins={}",
            listed.join(",")
        ))
    )
}

/// The environment twin of the init param `console_mcp`.
const CONSOLE_MCP_ENV: &str = "META_CONSOLE_MCP";

/// Whether the console mounts its MCP door: the init param `console_mcp`,
/// else `META_CONSOLE_MCP` (`env_value`, the variable's raw value), else it
/// does not. The precedence and the values are those of `console_read_only`
/// and `META_CONSOLE_READ_ONLY`: the init param wins and the variable is
/// then not read at all, an empty value counts as unset, and a value that
/// is no boolean refuses the launch. Pure, so the precedence is testable
/// without touching the process environment.
fn resolve_console_mcp(init_param: Option<bool>, env_value: Option<&str>) -> anyhow::Result<bool> {
    Ok(match init_param {
        Some(enabled) => enabled,
        None => match env_value {
            Some(value) => parse_env_bool(CONSOLE_MCP_ENV, value)?.unwrap_or(false),
            None => false,
        },
    })
}

/// The registry's resume key of a launch whose console mounts its MCP door
/// or not: the key itself while it does not, as a launch without the option
/// has it, and a key of its own otherwise. The console is built once, at
/// launch, so a launch that asks for the door must not be answered by a
/// runtime that serves none, nor the other way round. The discovery
/// namespace and the default mob's id do not follow it.
fn resume_key_with_console_mcp(key: String, console_mcp: bool) -> String {
    if console_mcp {
        format!("{:x}", Sha256::digest(format!("{key}\nconsole-mcp")))
    } else {
        key
    }
}

/// The console app this gateway serves: the runtime's reference router with
/// the stock console's visibility policy, listing nested mobs or not as
/// `nested_mobs` says.
fn console_reference_app(
    runtime: &meerkat_meta::UnifiedRuntime,
    decisions: RuntimeDecisionState,
    nested_mobs: meerkat_meta::NestedMobListing,
) -> axum::Router {
    runtime.build_reference_app_router_with_console_visibility_policy(
        decisions,
        meerkat_meta::stock_console_visibility_policy(nested_mobs),
    )
}

fn runtime_decision_state(
    console_ui: ConsoleUiConfig,
    console_read_only: bool,
) -> RuntimeDecisionState {
    RuntimeDecisionState::local_console(
        ConsolePolicy {
            require_app_auth: false,
            read_only: console_read_only,
            fetch_timeout_ms: None,
            ui: console_ui,
        },
        Some(BigQueryNaming {
            dataset: TUX_BIGQUERY_DATASET.to_string(),
            table: TUX_BIGQUERY_TABLE.to_string(),
        }),
    )
}

fn print_json_line(value: &Value) {
    let line = serde_json::to_string(value)
        .unwrap_or_else(|_| r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"serialization failed"}}"#.to_string());
    let mut stdout = io::stdout().lock();
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
}

/// A `meta/init` its parse refused, answered on the init's id when the line
/// names one, with the refusal's typed `error.data` when it has one (an
/// invalid `tool_grants` maximum answers `tool_grant_lifetime_invalid`, as
/// `rpc_gateway` answers it).
#[derive(Debug)]
struct InitRefusal {
    request_id: Value,
    error: anyhow::Error,
}

impl InitRefusal {
    fn data(&self) -> Option<Value> {
        self.error
            .downcast_ref::<meerkat_meta::tool_grant_options::ToolGrantLaunchOptionsError>()
            .and_then(meerkat_meta::tool_grant_options::ToolGrantLaunchOptionsError::data)
    }
}

impl std::fmt::Display for InitRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.error, f)
    }
}

impl std::error::Error for InitRefusal {}

fn parse_init_request(line: &str) -> Result<(Value, InitParams), InitRefusal> {
    // The init line is the first JSON this gateway takes from outside. A
    // line in which an object uses a key the JSON layer reserves for itself,
    // or whose arrays and objects nest deeper than a value is kept, is
    // refused before it is parsed, under its own id when that can be read.
    if let Some(refused) = meerkat::surface::RefusedJsonRpcLine::of(line) {
        return Err(InitRefusal {
            request_id: refused.id().cloned().unwrap_or(Value::Null),
            error: anyhow!(refused.message()),
        });
    }
    parse_init_line(line).map_err(|error| InitRefusal {
        request_id: serde_json::from_str::<Value>(line)
            .ok()
            .and_then(|raw| raw.get("id").cloned())
            .unwrap_or(Value::Null),
        error,
    })
}

fn parse_init_line(line: &str) -> anyhow::Result<(Value, InitParams)> {
    let raw: Value = serde_json::from_str(line).context("failed to parse init request")?;
    let method = raw
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if method != "meta/init" {
        return Err(anyhow!("expected meta/init, got {method}"));
    }
    let params = raw.get("params").cloned().unwrap_or_else(|| json!({}));
    // Key presence, not the deserialized Option: an explicit null must be
    // refused like any other supplied value, not read as absence.
    let prepared_application_supplied = params.get("prepared_application").is_some();
    // The launch's roster rows are read into the row type, which has no
    // member for tool overrides and would drop one without a word: a row
    // that names them refuses the launch, as the roster callback's does.
    if let Some(rows) = params.get("identity_roster") {
        meerkat_meta::identity_first::refuse_roster_rows_naming_tool_overrides(rows)
            .map_err(|refusal| anyhow!("identity_roster: {refusal}"))?;
    }
    // The same parser and refusals as rpc_gateway's
    // runtime_options.console_log, on the value as it was sent: a null is
    // refused there, and is refused here.
    if let Some(value) = params.get("console_log") {
        meerkat_meta::ConsoleLogRetention::from_launch_options(value, "console_log")
            .map_err(|refusal| anyhow!("{refusal}"))?;
    }
    let parsed: InitParams = serde_json::from_value(params).context("invalid init params")?;
    if parsed.runtime_options.is_some() {
        return Err(anyhow!(
            "runtime_options is not implemented by meta_gateway; it takes effect only on the \
             rpc_gateway binary (demo_llm, max_sessions, identity_bootstrap_mode, \
             experimental_live, declare_spec_update). Refusing rather than ignoring: a silently \
             dropped option arms nothing while looking deployed, and a dropped \
             declare_spec_update leaves the pinned-definition refusal in place while the \
             operator believes they cleared it"
        ));
    }
    if prepared_application_supplied || parsed.prepared_application.is_some() {
        return Err(anyhow!(
            "prepared_application is not implemented by meta_gateway; it takes effect only \
             through rpc_gateway::run_persistent_with_host in a host-composed application (for \
             example toolkit_gateway), whose native host authenticates it. Refusing \
             rather than ignoring: this binary would otherwise start from its workspace \
             definition or resume an existing runtime while the host believes the prepared \
             application is in force"
        ));
    }
    if let Some(document) = parsed.work_order_exchange_toml.as_deref() {
        // The same check and refusals as rpc_gateway's
        // runtime_options.work_order_exchange_toml: a document that is no
        // declaration, and a declaration that holds a row of another
        // gateway, refuse the init before anything is built.
        meerkat_meta::UnifiedRuntime::check_work_order_exchange_toml(document)
            .map_err(|error| anyhow!("work_order_exchange_toml {error}"))?;
    }
    if let Some(value) = parsed.mob_announcements.as_ref() {
        // The same parser and refusals as rpc_gateway's
        // runtime_options.mob_announcements. Enabled, it needs the durable
        // identity substrate and the persistent stores its database sits
        // beside.
        let enabled = meerkat_meta::mob_announcements::parse_options(value, "mob_announcements")
            .map_err(|error| anyhow!("{error}"))?
            .is_some();
        if enabled && parsed.identity_first == Some(false) {
            return Err(anyhow!(
                "mob_announcements needs the identity-first runtime and is refused with \
                 identity_first: false"
            ));
        }
        if enabled && parsed.persistent_sessions != Some(true) {
            return Err(anyhow!(
                "mob_announcements needs persistent_sessions: true: its database sits beside \
                 the persistent stores"
            ));
        }
    }
    if parsed.application_tool_policies.is_some() {
        return Err(anyhow!(
            "application_tool_policies is not implemented by meta_gateway; it takes effect only \
             on the rpc_gateway binary. Refusing rather than ignoring: a silently dropped policy \
             arms nothing while looking deployed, and the only later evidence would be an absence \
             of denials, which is what an armed and fully granted policy also produces"
        ));
    }
    if let Some(auth) = parsed.auth_config.as_ref() {
        meerkat_meta::console_auth_config::parse_console_auth_config(auth)
            .map_err(|error| anyhow!("{error}"))?;
    }
    meerkat_meta::tool_grant_options::ToolGrantLaunchOptions::parse(
        parsed.tool_grants.as_ref(),
        "tool_grants",
    )?;
    if let Some(root) = parsed.provider_credentials_root.as_deref() {
        meerkat_meta::gateway_composition::validate_provider_credentials_root(root)
            .map_err(|error| anyhow!("provider_credentials_root: {error}"))?;
    }
    if let Some(voice) = parsed.console_voice.as_ref() {
        if !cfg!(feature = "openai-live") {
            return Err(anyhow!(
                "console_voice requires a gateway built with openai-live"
            ));
        }
        if !parsed.persistent_sessions.unwrap_or(false) || parsed.auth_config.is_none() {
            return Err(anyhow!(
                "console_voice requires persistent_sessions and auth_config"
            ));
        }
        meerkat_meta::public_live_config::PublicLiveRegistration::parse_console(voice)
            .map_err(|error| anyhow!("console_voice: {error}"))?;
    }
    Ok((raw.get("id").cloned().unwrap_or(Value::Null), parsed))
}

/// Resolve the HTTP listen address: init param, then `--http-listen`, then
/// `META_HTTP_LISTEN_ADDR`, then loopback on an ephemeral port. Pure so the
/// precedence is testable without touching the process environment. An empty
/// environment value counts as unset, like `env_bool`.
fn resolve_http_listen(
    init_param: Option<&str>,
    flag: Option<SocketAddr>,
    env_value: Option<&str>,
) -> Result<SocketAddr, String> {
    if let Some(value) = init_param {
        return meerkat_meta::gateway_composition::parse_http_listen_addr(value)
            .map_err(|error| error.to_string());
    }
    if let Some(addr) = flag {
        return Ok(addr);
    }
    match env_value.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => meerkat_meta::gateway_composition::parse_http_listen_addr(value)
            .map_err(|error| format!("META_HTTP_LISTEN_ADDR: {error}")),
        None => Ok(meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN),
    }
}

fn env_bool(name: &str) -> anyhow::Result<Option<bool>> {
    let Ok(value) = std::env::var(name) else {
        return Ok(None);
    };
    parse_env_bool(name, &value)
}

/// The boolean the environment variable `name` holds as `value`: `None` for
/// an empty value, which counts as unset, and an error naming the variable
/// for a value that is no boolean.
fn parse_env_bool(name: &str, value: &str) -> anyhow::Result<Option<bool>> {
    let normalized = value.trim().to_ascii_lowercase();
    match normalized.as_str() {
        "" => Ok(None),
        "1" | "true" | "yes" | "on" => Ok(Some(true)),
        "0" | "false" | "no" | "off" => Ok(Some(false)),
        _ => Err(anyhow!("{name} must be a boolean value")),
    }
}

fn init_response(
    request_id: Value,
    runtime_id: &str,
    http_base_url: &str,
    launch_state: &str,
    control_listen_address: Option<&str>,
    http_public_base_url: Option<&str>,
) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": request_id,
        "result": {
            "contract_version": META_CONTRACT_VERSION,
            "runtime_id": runtime_id,
            "http_base_url": http_base_url,
            // Proxy-facing base the launch advertised (http_public_base_url
            // init param); null when none was declared. Never bound.
            // Wire-additive optional field.
            "http_public_base_url": http_public_base_url,
            "launch_state": launch_state,
            // Dialable address of the cross-mob control listener when the
            // gateway was launched with --control-listen (real bound port
            // for tcp://host:0); null otherwise. Peers put this address in
            // their contact directories. Wire-additive optional field.
            "control_listen_address": control_listen_address,
        }
    })
}

/// Marker error: `run()` has already written the init reply for this failure
/// on the request id (`-32602` for a refused declaration, `-32603` for a
/// failed bind), so `main` must not write a second, id-less one.
#[derive(Debug)]
struct InitReplied;

impl std::fmt::Display for InitReplied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("meta/init was refused; the reply is already on stdout")
    }
}

impl std::error::Error for InitReplied {}

/// Write a typed init refusal on the request id and return the marker
/// `run()` propagates. Invalid declarations are `-32602` (the same code
/// `rpc_gateway` answers with), so an SDK gets a caller action rather than an
/// "internal error" with a null id.
fn refuse_init(request_id: &Value, code: i64, message: String) -> anyhow::Error {
    refuse_init_with_data(request_id, code, message, None)
}

/// [`refuse_init`] with the refusal's typed `error.data`.
fn refuse_init_with_data(
    request_id: &Value,
    code: i64,
    message: String,
    data: Option<Value>,
) -> anyhow::Error {
    tracing::warn!(code, %message, "meta/init refused");
    let mut response = init_error(request_id.clone(), code, message);
    if let Some(data) = data {
        response["error"]["data"] = data;
    }
    print_json_line(&response);
    anyhow::Error::new(InitReplied)
}

/// The init refusal of a runtime bootstrap that failed, in the form
/// `rpc_gateway` answers it: on the request id, with the reason in the
/// message. A composition provenance refusal is a deliberate refusal, not an
/// internal error, so it carries its own code
/// ([`meerkat_meta::COMPOSITION_PROVENANCE_CODE`]) with the refusal's kind
/// and facts as data; every other bootstrap failure stays `-32603`.
fn refuse_bootstrap(
    request_id: &Value,
    error: &meerkat_meta::UnifiedRuntimeBootstrapError,
) -> anyhow::Error {
    let message = format!("Runtime bootstrap failed: {error}");
    match error.composition_provenance() {
        Some(refusal) => refuse_init_with_data(
            request_id,
            meerkat_meta::COMPOSITION_PROVENANCE_CODE,
            message,
            // `None` only if the refusal does not serialize, which leaves
            // the typed code and the message intact.
            serde_json::to_value(refusal.refusal()).ok(),
        ),
        None => refuse_init(request_id, -32603, message),
    }
}

fn init_error(request_id: Value, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": request_id,
        "error": {
            "code": code,
            "message": message,
        }
    })
}

const STORAGE_MIGRATE_USAGE: &str = "usage: meta_gateway storage-migrate --state-dir <dir> \
     [--apply] [--adopt <path>] [--session-db <file>] [--json]\n\
     Fenced offline migration of one Meta state directory \
     (storage-unification M6): ledger baseline, legacy-spelling renames, \
     twin reconciliation, leftover census.\n\
     Dry-run by default; --apply mutates under the exclusive maintenance \
     fence. --adopt <path> resolves a divergent file-name twin by adopting \
     that copy and archiving the rest read-only (requires --apply).\n\
     --session-db <file> takes the session database a 0.9.3 meta_gateway's \
     store_path named into the layout as sessions.sqlite3 (a twin of any other \
     sessions copy), then leaves a retired stamp at its old path that a 0.9.3 \
     gateway refuses. Stop every process using the directory first.\n\
     --acknowledge-skipped <SESSION_ID> (repeatable) authorises the ledger \
     bump to proceed despite a blob row that cannot be parsed as a session. \
     Acknowledgement is BY ROW ID, never by count: a row you did not name \
     still blocks, so a later run cannot silently authorise a different set \
     than the one you read.\n\
     Exit codes: 0 clean, 1 refusals or fence/store failure, 2 usage error.";

/// Maintenance verb: `meta_gateway storage-migrate`. Runs the five-case
/// M6 migration pass and prints the report. Like the H3 verb, it is a
/// standalone argv verb bypassing the stdin init handshake — migration is
/// never an eager side effect of ordinary gateway startup.
fn run_storage_migrate(args: &[String]) -> i32 {
    let mut state_dir: Option<PathBuf> = None;
    let mut adopt: Option<PathBuf> = None;
    let mut session_db: Option<PathBuf> = None;
    let mut apply = false;
    let mut json = false;
    let mut acknowledged_rows: std::collections::BTreeSet<String> =
        std::collections::BTreeSet::new();
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--state-dir" => match iter.next() {
                Some(value) => state_dir = Some(PathBuf::from(value)),
                None => {
                    eprintln!("--state-dir requires a directory\n{STORAGE_MIGRATE_USAGE}");
                    return 2;
                }
            },
            "--adopt" => match iter.next() {
                Some(value) => adopt = Some(PathBuf::from(value)),
                None => {
                    eprintln!("--adopt requires a path\n{STORAGE_MIGRATE_USAGE}");
                    return 2;
                }
            },
            "--session-db" => match iter.next() {
                Some(value) => session_db = Some(PathBuf::from(value)),
                None => {
                    eprintln!("--session-db requires a file\n{STORAGE_MIGRATE_USAGE}");
                    return 2;
                }
            },
            "--acknowledge-skipped" => match iter.next() {
                Some(value) => {
                    acknowledged_rows.insert(value.clone());
                }
                None => {
                    eprintln!(
                        "--acknowledge-skipped requires a session id\n{STORAGE_MIGRATE_USAGE}"
                    );
                    return 2;
                }
            },
            "--apply" => apply = true,
            "--json" => json = true,
            "--help" | "-h" => {
                println!("{STORAGE_MIGRATE_USAGE}");
                return 0;
            }
            other => {
                eprintln!("unknown argument {other:?}\n{STORAGE_MIGRATE_USAGE}");
                return 2;
            }
        }
    }
    let Some(state_dir) = state_dir else {
        eprintln!("--state-dir is required\n{STORAGE_MIGRATE_USAGE}");
        return 2;
    };
    if adopt.is_some() && !apply {
        eprintln!("--adopt requires --apply\n{STORAGE_MIGRATE_USAGE}");
        return 2;
    }
    let mode = if apply {
        meerkat_meta::MigrateMode::Apply
    } else {
        meerkat_meta::MigrateMode::DryRun
    };
    let report = meerkat_meta::migrate_state_dir_with_session_db(
        &state_dir,
        mode,
        adopt.as_deref(),
        &acknowledged_rows,
        session_db.as_deref(),
    );
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("failed to serialize migrate report: {error}");
                return 1;
            }
        }
    } else {
        print_migrate_report_text(&report);
    }
    i32::from(report.has_errors())
}

fn print_migrate_report_text(report: &meerkat_meta::MetaMigrateReport) {
    let mode = match report.mode {
        meerkat_meta::MigrateMode::Apply => "apply",
        _ => "dry-run",
    };
    println!(
        "Storage migrate ({mode}) over {} ({} database(s) fenced):",
        report.state_dir.display(),
        report.fenced_databases.len()
    );
    if let Some(session_db) = &report.session_db {
        let path = session_db.path.display();
        match &session_db.outcome {
            meerkat_meta::SessionDbOutcome::WouldMove => {
                println!("session database {path}: joins the sessions slot (see renames/twins)");
            }
            meerkat_meta::SessionDbOutcome::Moved { tripwire } => println!(
                "session database {path}: moved into the layout; retired stamp left at {}",
                tripwire.display()
            ),
            meerkat_meta::SessionDbOutcome::AlreadyMoved => {
                println!("session database {path}: already moved (it holds the retired stamp)");
            }
            meerkat_meta::SessionDbOutcome::AlreadyInLayout => {
                println!("session database {path}: already in the layout");
            }
            meerkat_meta::SessionDbOutcome::TripwireOwed => println!(
                "session database {path}: an earlier run moved it and did not write its retired \
                 stamp; --apply writes it"
            ),
            meerkat_meta::SessionDbOutcome::Refused { refusal } => {
                println!("session database {path}: REFUSED: {refusal}");
            }
            _ => println!("session database {path}: {:?}", session_db.outcome),
        }
    }
    if let Some(backfill) = &report.head_canonical_backfill {
        // The head-canonical crossing is the one irreversible thing this verb
        // does, so its outcome is printed before anything else and states
        // explicitly whether the ledger advanced.
        println!(
            "head-canonical backfill: {} converted of {} pending",
            backfill.converted.len(),
            backfill.examined
        );
        if !backfill.skipped_unparseable.is_empty() {
            println!(
                "  {} blob row(s) could not be parsed as sessions and are NOT converted; \
                 the ledger will not advance until each is acknowledged by id \
                 (--acknowledge-skipped <SESSION_ID>): {}",
                backfill.skipped_unparseable.len(),
                backfill.skipped_unparseable.join(", ")
            );
        }
        for (session_id, failure) in &backfill.failures {
            if session_id.is_empty() {
                println!("  REFUSED: {failure}");
            } else {
                println!("  FAILED {session_id}: {failure}");
            }
        }
        if backfill.ledger_stamped {
            println!(
                "  ledger STAMPED v2 - the corpus is wholly head-canonical; \
                 rollback to a pre-head-canonical release is no longer possible"
            );
        } else if backfill.applied {
            println!(
                "  ledger LEFT AT v1 - the crossing is incomplete, so rollback \
                 remains available; re-run to resume"
            );
        }
    }
    for twin in &report.twins {
        println!("twin [{}]:", twin.slot);
        for path in &twin.paths {
            println!("  copy: {}", path.display());
        }
        println!(
            "  rows: {} equal across all copies; byte-identical: {}",
            twin.rows_equal, twin.byte_identical
        );
        for row in &twin.rows {
            let status = match &row.status {
                meerkat_meta::DivergenceStatus::Equal => "equal".to_string(),
                meerkat_meta::DivergenceStatus::Divergent => "divergent".to_string(),
                meerkat_meta::DivergenceStatus::OnlyIn { location } => {
                    format!("only in {}", location.display())
                }
                _ => "unknown".to_string(),
            };
            println!("    {}: {status}", row.key);
        }
        match &twin.resolution {
            meerkat_meta::TwinResolution::Refused { reason } => {
                println!("  resolution: REFUSED — {reason}");
            }
            meerkat_meta::TwinResolution::Deduped { kept, archived } => {
                println!("  resolution: deduped, kept {}", kept.display());
                for archive in archived {
                    println!("    archived read-only: {}", archive.display());
                }
            }
            meerkat_meta::TwinResolution::Adopted { adopted, archived } => {
                println!("  resolution: adopted {}", adopted.display());
                for archive in archived {
                    println!("    archived read-only: {}", archive.display());
                }
            }
            _ => println!("  resolution: unknown"),
        }
        for note in &twin.notes {
            println!("  note: {note}");
        }
        for error in &twin.errors {
            println!("  error: {error}");
        }
    }
    for rename in &report.renames {
        let action = match rename.action {
            meerkat_meta::RenameAction::WouldRename => "would rename",
            meerkat_meta::RenameAction::Renamed => "renamed",
            meerkat_meta::RenameAction::Refused => "REFUSED",
            _ => "unknown",
        };
        println!(
            "rename [{}]: {} -> {} ({action}, {} sibling(s), wal checkpointed: {})",
            rename.slot,
            rename.from.display(),
            rename.to.display(),
            rename.siblings.len(),
            rename.wal_checkpointed
        );
    }
    for entry in &report.ledger {
        let action = match entry.action {
            meerkat_meta::LedgerBaselineAction::WouldStamp => "would-stamp",
            meerkat_meta::LedgerBaselineAction::Recorded => "recorded",
            meerkat_meta::LedgerBaselineAction::Stamped => "stamped",
            meerkat_meta::LedgerBaselineAction::AlreadyCurrent => "already-current",
            meerkat_meta::LedgerBaselineAction::ReportOnly => "report-only",
            meerkat_meta::LedgerBaselineAction::Exempt => "exempt",
            _ => "unknown",
        };
        let describe =
            |version: Option<i64>| version.map_or_else(|| "none".to_string(), |v| v.to_string());
        println!(
            "ledger {} [{}]: {} -> {} ({action})",
            entry.database.display(),
            entry.domain,
            describe(entry.before),
            describe(entry.after)
        );
    }
    for finding in &report.findings {
        let path = finding
            .path
            .as_ref()
            .map(|path| format!(" at {}", path.display()))
            .unwrap_or_default();
        println!("leftover [{}] {}{path}", finding.code, finding.message);
    }
    for note in &report.notes {
        println!("note: {note}");
    }
    for error in &report.errors {
        println!("error: {error}");
    }
    println!("storage migrate: {} error(s)", report.errors.len());
}

const STORAGE_ADOPT_PREDECESSOR_USAGE: &str = "usage: meta_gateway storage-adopt-predecessor \
     --state-dir <dir> [--gateway-home <dir>] [--predecessor-home <dir>] \
     [--user-gateway-home] [--mob-config <file>]... [--acknowledge-ignored-keys] \
     [--apply] [--json]\n\
     One-shot, offline adoption of one predecessor (pre-0.9) installation: \
     renames the metadata and console database files and the gateway's \
     memory ledger file (at its one fixed path in the state directory; no \
     other path is searched or touched), rewrites the schema ledger domains \
     and the metadata table, renames the creator field of each mob \
     composition manifest (*.composition.json) in the state directory, \
     keeping every other byte, retargets the steward dream schedule, and \
     moves a predecessor gateway home in scope with its established peer \
     key, host pins, control audiences and flow-editor drafts.\n\
     Scope: the state directory alone unless a gateway home is in scope. \
     --gateway-home names the home a predecessor home becomes, and the \
     predecessor home defaults to its predecessor sibling. \
     --user-gateway-home brings the invoking user's own gateway home into \
     scope (the derived XDG home and its predecessor sibling); it is never \
     in scope otherwise. An unfinished adoption resumes with the homes its \
     journal recorded; named homes that differ are refused.\n\
     --state-dir must be the installation's state directory, exactly as the \
     startup refusal names it: the persistent_state of rpc_gateway and the \
     SDK builders, or the store_path directory of meta_gateway (the parent \
     of an explicit session database file). Adoption never infers it.\n\
     --mob-config names the mob definition the installation boots with \
     (mob.toml, or a definition.json); repeat it for each mob. Planning \
     reads the definition each persistent mob storage holds now, from a \
     private copy of its event log (the store itself is never opened \
     through its owner), and names every key that the predecessor release \
     which created the store ignored (model_fallback before 0.8.34, \
     tools.deny before 0.8.46), that Meta 0.9 applies and that the held \
     definition does not record. A key a later release recorded there is in \
     force and is not named. Named keys refuse adoption before any change: \
     remove them to keep the behaviour the store has run with, or pass \
     --acknowledge-ignored-keys and then advance the stored definition once \
     with the one-shot mob definition update to apply them; resuming never \
     applies them, and an authoritative resume that keeps them refuses as \
     divergent. A --mob-config that does not parse, or that declares a \
     top-level [self_hosted] or [realm] table, is refused before planning.\n\
     Precondition: every process using the installation is stopped; the \
     run refuses while a runtime registry lists a live process, and fences \
     every database it touches. The fence covers SQLite databases only: \
     nothing fences the memory ledger's JSON writer or the composition \
     manifests, so the stopped installation is what keeps writers away, and \
     a ledger or manifest changed since planning is detected, not \
     prevented. A leftover stage of an interrupted ledger write or manifest \
     rename, a renamed ledger beside the predecessor one, or a manifest \
     whose creator field cannot be judged, is refused for manual \
     resolution. Each rename is made durable with directory fsyncs on Unix \
     only.\n\
     Dry-run by default and read-only. --apply writes the adoption journal \
     (meta-adoption.json in the state directory) before its first change \
     and stops at the first failure; rerun to resume an unfinished \
     adoption. Startup refuses until the journal records it complete.\n\
     Exit codes: 0 clean, 1 refusals or failures, 2 usage error.";

/// Maintenance verb: `meta_gateway storage-adopt-predecessor`. Never an
/// eager side effect of startup: startup refuses predecessor state and
/// points here.
fn run_storage_adopt_predecessor(args: &[String]) -> i32 {
    let mut state_dir: Option<PathBuf> = None;
    let mut gateway_home: Option<PathBuf> = None;
    let mut predecessor_home: Option<PathBuf> = None;
    let mut user_gateway_home = false;
    let mut mob_configs: Vec<PathBuf> = Vec::new();
    let mut acknowledge_ignored_keys = false;
    let mut apply = false;
    let mut json = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let slot = match arg.as_str() {
            "--state-dir" => &mut state_dir,
            "--gateway-home" => &mut gateway_home,
            "--predecessor-home" => &mut predecessor_home,
            "--user-gateway-home" => {
                user_gateway_home = true;
                continue;
            }
            "--mob-config" => {
                let Some(file) = iter.next() else {
                    eprintln!("--mob-config requires a file\n{STORAGE_ADOPT_PREDECESSOR_USAGE}");
                    return 2;
                };
                mob_configs.push(PathBuf::from(file));
                continue;
            }
            "--acknowledge-ignored-keys" => {
                acknowledge_ignored_keys = true;
                continue;
            }
            "--apply" => {
                apply = true;
                continue;
            }
            "--json" => {
                json = true;
                continue;
            }
            "--help" | "-h" => {
                println!("{STORAGE_ADOPT_PREDECESSOR_USAGE}");
                return 0;
            }
            other => {
                eprintln!("unknown argument {other:?}\n{STORAGE_ADOPT_PREDECESSOR_USAGE}");
                return 2;
            }
        };
        match iter.next() {
            Some(value) => *slot = Some(PathBuf::from(value)),
            None => {
                eprintln!("{arg} requires a directory\n{STORAGE_ADOPT_PREDECESSOR_USAGE}");
                return 2;
            }
        }
    }
    let Some(state_dir) = state_dir else {
        eprintln!("--state-dir is required\n{STORAGE_ADOPT_PREDECESSOR_USAGE}");
        return 2;
    };
    if predecessor_home.is_some() && gateway_home.is_none() && !user_gateway_home {
        eprintln!(
            "--predecessor-home needs the gateway home it becomes: name it with \
             --gateway-home, or pass --user-gateway-home for the derived home\n\
             {STORAGE_ADOPT_PREDECESSOR_USAGE}"
        );
        return 2;
    }
    if acknowledge_ignored_keys && mob_configs.is_empty() {
        eprintln!(
            "--acknowledge-ignored-keys needs a definition to check: name it with \
             --mob-config\n{STORAGE_ADOPT_PREDECESSOR_USAGE}"
        );
        return 2;
    }
    // Each definition is read the way meta_gateway reads its workspace
    // definition: a file that does not parse, or a mob.toml that declares a
    // host-config table, is refused here, before planning.
    let mut definitions = Vec::with_capacity(mob_configs.len());
    for path in &mob_configs {
        match load_adoption_mob_config(path) {
            Ok(definition) => definitions.push((path.display().to_string(), definition)),
            Err(reason) => {
                eprintln!("--mob-config {}: {reason}", path.display());
                return 1;
            }
        }
    }
    // Named homes bind; derived ones are defaults that an unfinished
    // adoption replaces with the homes its journal recorded.
    let homes_explicit = gateway_home.is_some() || predecessor_home.is_some();
    // The invoking user's own gateway home is that user's state, not part of
    // the installation `--state-dir` names: it is derived only on request.
    let gateway_home = match gateway_home {
        Some(home) => Some(home),
        None if user_gateway_home => match meerkat_meta::storage_layout::derived_gateway_home() {
            Ok(home) => Some(home),
            Err(error) => {
                eprintln!("--user-gateway-home: {error}");
                return 1;
            }
        },
        None => None,
    };
    let predecessor_home = predecessor_home.or_else(|| {
        gateway_home
            .as_deref()
            .and_then(meerkat_meta::storage_predecessor::predecessor_gateway_home_beside)
            .filter(|path| path.is_dir())
    });
    let request = meerkat_meta::storage_predecessor::PredecessorAdoptRequest {
        state_dir,
        predecessor_home,
        gateway_home,
        homes_explicit,
        mode: if apply {
            meerkat_meta::MigrateMode::Apply
        } else {
            meerkat_meta::MigrateMode::DryRun
        },
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("failed to start the adoption runtime: {error}");
            return 1;
        }
    };
    let report = runtime.block_on(
        meerkat_meta::storage_predecessor::adopt_predecessor_state_with_definitions(
            &request,
            &meerkat_meta::storage_predecessor::PredecessorDefinitionCheck::new(
                definitions,
                acknowledge_ignored_keys,
            ),
        ),
    );
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("failed to serialize adoption report: {error}");
                return 1;
            }
        }
    } else {
        let mode = if apply { "apply" } else { "dry-run" };
        println!(
            "Predecessor adoption ({mode}) of {}: changed state: {}, complete: {}",
            report.state_dir.display(),
            report.changed_state,
            report.complete
        );
        for action in &report.actions {
            let outcome = match &action.outcome {
                meerkat_meta::storage_predecessor::PredecessorOutcome::Planned => {
                    "planned".to_string()
                }
                meerkat_meta::storage_predecessor::PredecessorOutcome::Applied => {
                    "applied".to_string()
                }
                meerkat_meta::storage_predecessor::PredecessorOutcome::Refused(reason) => {
                    format!("refused, nothing changed: {reason}")
                }
                meerkat_meta::storage_predecessor::PredecessorOutcome::Failed(reason) => {
                    format!("FAILED after changes, rerun to resume: {reason}")
                }
            };
            println!(
                "  {:?} {}: {} -> {} ({outcome})",
                action.item, action.subject, action.from, action.to
            );
        }
        for ignored in &report.ignored_keys {
            println!(
                "  IgnoredKeys {} ({}): {} ignored by predecessor release {} ({})",
                ignored.manifest,
                ignored.source,
                ignored.keys.join(", "),
                ignored.created_by,
                if ignored.acknowledged {
                    "acknowledged"
                } else {
                    "refused, nothing changed"
                }
            );
        }
        for note in &report.notes {
            println!("  note: {note}");
        }
        for error in &report.errors {
            println!("  ERROR: {error}");
        }
    }
    i32::from(report.has_errors())
}

/// Read a `--mob-config` definition the way meta_gateway reads its
/// workspace definition: a `.json` file as a serialized definition (its
/// `definition.json`), anything else as `mob.toml` through Meerkat's
/// definition parser (with the upgrade note a refused profile prompt key
/// carries), then the refusal of the host-config tables that parser would
/// drop.
fn load_adoption_mob_config(path: &Path) -> Result<MobDefinition, String> {
    let text = fs::read_to_string(path).map_err(|error| format!("failed to read: {error}"))?;
    if path
        .extension()
        .is_some_and(|extension| extension == "json")
    {
        return serde_json::from_str::<MobDefinition>(&text)
            .map_err(|error| format!("not a mob definition: {error}"));
    }
    let definition = MobDefinition::from_toml(&text).map_err(|error| {
        meerkat_meta::gateway_composition::describe_mob_definition_error(&error)
    })?;
    meerkat_meta::gateway_composition::refuse_host_config_tables_in_mob_toml(&text)
        .map_err(|table| table.to_string())?;
    Ok(definition)
}

const IDENTITY_CENSUS_USAGE: &str = "usage: meta_gateway identity-census --state-dir <dir> \
     [--scratch-dir <dir>] [--json]\n\
     Offline, read-only census of the identities a native (0.9.4) state \
     directory holds. Per identity: the session, generation and mob member \
     id of Core's last binding, whether the member is live and its runtime \
     id while it is, the runtime id under which runtime.sqlite holds the \
     session's authority, whether Core's catalog marks the session \
     lifecycle-terminal, whether a held completion is owed, and the pending \
     first-boot row. The bindings are read from the directory's mob store \
     the way the gateway's identity views read them; in-memory mob storage \
     keeps none across a restart, so those facts are null there. For the \
     directory, it also counts the mob store's identity-store rows of schema \
     version 2 or later (store-owned identities and the tombstones of removed \
     names, archived and unreadable ones counted apart), which a release on \
     Core 0.9.8 or earlier does not read. Run it on \
     a directory no gateway uses (a copy is fine): a directory a runtime \
     holds is refused, and so is one that is not in the native layout \
     (migrate it with storage-migrate-native first). It writes nothing in \
     the directory: it works on copies of the top-level files it reads, taken \
     into a temporary directory (or under --scratch-dir) and removed when \
     the run ends. A run that is killed leaves that directory behind \
     (meta-identity-census-* in the temporary directory, \
     .meta-identity-census-* under --scratch-dir). The location needs free \
     space for the copies: runtime.sqlite, the mob store, the continuity and \
     sessions databases and the directory's other files. Not copied: the \
     stores the census never opens (the Console log, the metadata, schedule, \
     WorkGraph, council, mob announcement and extension-state stores), the \
     registered backups, the quarantined files and the -shm indexes.\n\
     --json prints the report as JSON (format meerkat-meta.identity-census, \
     version 1).\n\
     Exit codes: 0 read, 1 refused, 2 usage error.";

/// Maintenance verb: `meta_gateway identity-census`.
fn run_identity_census(args: &[String]) -> i32 {
    let mut state_dir: Option<PathBuf> = None;
    let mut scratch_dir: Option<PathBuf> = None;
    let mut json = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--state-dir" => match iter.next() {
                Some(value) => state_dir = Some(PathBuf::from(value)),
                None => {
                    eprintln!("--state-dir requires a directory\n{IDENTITY_CENSUS_USAGE}");
                    return 2;
                }
            },
            "--scratch-dir" => match iter.next() {
                Some(value) => scratch_dir = Some(PathBuf::from(value)),
                None => {
                    eprintln!("--scratch-dir requires a directory\n{IDENTITY_CENSUS_USAGE}");
                    return 2;
                }
            },
            "--json" => json = true,
            "--help" | "-h" => {
                println!("{IDENTITY_CENSUS_USAGE}");
                return 0;
            }
            other => {
                eprintln!("unknown argument {other:?}\n{IDENTITY_CENSUS_USAGE}");
                return 2;
            }
        }
    }
    let Some(state_dir) = state_dir else {
        eprintln!("--state-dir is required\n{IDENTITY_CENSUS_USAGE}");
        return 2;
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("failed to start the census runtime: {error}");
            return 1;
        }
    };
    let report = runtime.block_on(
        meerkat_meta::storage_migrate_native::identity_census_offline(
            &state_dir,
            scratch_dir.as_deref(),
        ),
    );
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("failed to serialize the identity census: {error}");
                return 1;
            }
        }
    } else {
        print!("{}", identity_census_text(&report));
    }
    i32::from(report.refusal.is_some())
}

fn identity_census_text(
    report: &meerkat_meta::storage_migrate_native::IdentityCensusReport,
) -> String {
    use meerkat_meta::storage_migrate_native::{IdentityCensusRefusal, PendingFirstBootRow};
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(out, "Identity census of {}:", report.state_dir.display());
    if let Some(refusal) = &report.refusal {
        let _ = writeln!(out, "Refused: {refusal:?}");
        if let IdentityCensusRefusal::NeedsMigration { remedy, .. }
        | IdentityCensusRefusal::MigrationIncomplete { remedy, .. } = refusal
        {
            let _ = writeln!(out, "  {remedy}");
        }
        return out;
    }
    match &report.mob_store {
        Some(mob_store) => {
            let _ = writeln!(out, "  mob store: {}", mob_store.display());
        }
        None => {
            let _ = writeln!(out, "  mob store: none");
        }
    }
    if let Some(note) = report.mob_store_note {
        let _ = writeln!(out, "  note: {note}");
    }
    if let Some(rows) = &report.identity_store_rows {
        let _ = writeln!(
            out,
            "  identity-store rows of schema version 2 or later: {} ({} archived, {} \
             tombstone(s), {} unreadable)",
            rows.created_rows, rows.archived, rows.tombstones, rows.unreadable
        );
    }
    for entry in &report.identities {
        let mut line = format!(
            "  {}: session {}, generation {}, member {}, {}",
            entry.identity,
            entry.session_id.as_deref().unwrap_or("-"),
            entry
                .generation
                .map_or_else(|| "-".to_owned(), |generation| generation.to_string()),
            entry.member_id.as_deref().unwrap_or("-"),
            if entry.live { "live" } else { "not live" },
        );
        if let Some(agent_runtime_id) = &entry.agent_runtime_id {
            let _ = write!(line, ", agent runtime {agent_runtime_id}");
        }
        let _ = write!(
            line,
            ", runtime {}",
            entry.runtime_id.as_deref().unwrap_or("-")
        );
        if entry.retired {
            line.push_str(", retired");
        }
        if entry.held_completion_owed {
            line.push_str(", held completion owed");
        }
        match &entry.pending_first_boot_row {
            Some(PendingFirstBootRow::Resume { session, .. }) => {
                let _ = write!(line, ", first-boot resume row pending (session {session})");
            }
            Some(PendingFirstBootRow::Fresh {
                retired_session, ..
            }) => {
                let _ = write!(
                    line,
                    ", first-boot fresh row pending (retired session {retired_session})"
                );
            }
            Some(_) => line.push_str(", first-boot row pending"),
            None => {}
        }
        let _ = writeln!(out, "{line}");
    }
    out
}

const IDENTITY_RESET_USAGE: &str = "usage: meta_gateway identity-reset \
     --state-dir <dir> --identity <identity> [--mob-store <path>] [--apply] [--json]\n\
     Give one identity of a stopped state directory a fresh life at its next \
     start. Nothing in Core is written now: the reset is a row in the \
     directory's first-boot manifest, naming the session of Core's last \
     binding of the identity, and the next roster compile that lists the \
     identity carries it out. A live member is replaced by its successor on a \
     fresh session and stays live; a retired one gets a fresh session and \
     stays dormant. The old session stays in Core's store, bound to nothing. \
     As for the online reset, a live member's old session is distilled into \
     agent memory once the row is carried out (with agent memory \
     configured); nothing of a retired one's is.\n\
     Stop every process that uses the directory first: a process hosting a \
     runtime is refused, and the directory is held as storage-migrate-native \
     holds it. The directory must be in the native layout (run \
     storage-migrate-native first), and Core's member history must bind the \
     identity to a session. An identity a host adopted (Core holds an identity \
     intent row for it) is refused: change it through the host that declared \
     it. A manifest that already holds another row for the identity is \
     refused: start the runtime once so it is carried out. An identity that \
     owes its host a held completion (a held-completion mark, and no binding \
     in Core) is refused: run the host's held bootstrap. Beside a binding the \
     mark is stale: the next start drops it, and the report says so.\n\
     A dry run (the default) checks everything and reports the session it \
     would retire and whether its binding is live or retired; --apply writes \
     the row, replacing the manifest atomically; identity-reset keeps no copy \
     of the manifest it rewrites. If the manifest becomes unreadable, move it \
     aside. If no runtime has started since storage-migrate-native --apply, \
     restore the copy that run kept and run identity-reset again for every \
     reset made since; otherwise restore no older copy, start with no \
     manifest, and run identity-reset again for each reset made since the \
     last start. Removing the manifest also drops a migration row still \
     pending for an identity the roster does not list: that identity starts \
     fresh when it is added back, and nothing reports it, so compare against \
     the last identity-census output before removing it.\n\
     The mob store is <dir>/event_log.sqlite3 when present; name another with \
     --mob-store, as for storage-migrate-native.\n\
     Exit codes: 0 done, 1 refused, 2 usage error.";

/// Maintenance verb: `meta_gateway identity-reset`.
fn run_identity_reset(args: &[String]) -> i32 {
    let mut state_dir: Option<PathBuf> = None;
    let mut identity: Option<String> = None;
    let mut mob_store: Option<PathBuf> = None;
    let mut apply = false;
    let mut json = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--state-dir" => match iter.next() {
                Some(value) => state_dir = Some(PathBuf::from(value)),
                None => {
                    eprintln!("--state-dir requires a directory\n{IDENTITY_RESET_USAGE}");
                    return 2;
                }
            },
            "--identity" => match iter.next() {
                Some(value) => identity = Some(value.clone()),
                None => {
                    eprintln!("--identity requires an identity\n{IDENTITY_RESET_USAGE}");
                    return 2;
                }
            },
            "--mob-store" => match iter.next() {
                Some(value) => mob_store = Some(PathBuf::from(value)),
                None => {
                    eprintln!("--mob-store requires a path\n{IDENTITY_RESET_USAGE}");
                    return 2;
                }
            },
            "--apply" => apply = true,
            "--json" => json = true,
            "--help" | "-h" => {
                println!("{IDENTITY_RESET_USAGE}");
                return 0;
            }
            other => {
                eprintln!("unknown argument {other:?}\n{IDENTITY_RESET_USAGE}");
                return 2;
            }
        }
    }
    let (Some(state_dir), Some(identity)) = (state_dir, identity) else {
        eprintln!("--state-dir and --identity are required\n{IDENTITY_RESET_USAGE}");
        return 2;
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("failed to start the reset runtime: {error}");
            return 1;
        }
    };
    let mut request =
        meerkat_meta::storage_migrate_native::IdentityResetRequest::new(&state_dir, identity);
    if let Some(mob_store) = mob_store {
        request = request.with_mob_store(mob_store);
    }
    if apply {
        request = request.with_apply();
    }
    let report = runtime.block_on(meerkat_meta::storage_migrate_native::reset_identity(
        &request,
    ));
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("failed to serialize the reset report: {error}");
                return 1;
            }
        }
    } else {
        let mode = if apply { "apply" } else { "dry-run" };
        println!(
            "Identity reset ({mode}) of {} in {}:",
            report.identity,
            report.state_dir.display()
        );
        if let Some(session) = &report.retired_session {
            let state = report.binding_state.unwrap_or("unknown");
            println!("  retired session: {session} (binding {state})");
        }
        let next_start = if report.binding_state == Some("live") {
            "the next start replaces the live member by its successor on a fresh session; the \
             identity stays live"
        } else {
            "the next start gives the identity a fresh session; it stays dormant"
        };
        if report.stale_held_completion_mark {
            println!("  a stale held-completion mark names the identity; the next start drops it");
        }
        match &report.refusal {
            Some(refusal) => println!("  REFUSED: {refusal}"),
            None if report.already_pending => {
                println!("  the same reset row is already pending; nothing to write");
            }
            None if report.written => println!("  wrote the reset row: {next_start}"),
            None => println!("  clean: --apply writes the reset row, and {next_start}"),
        }
    }
    i32::from(report.refused())
}

const STORAGE_MIGRATE_NATIVE_USAGE: &str = "usage: meta_gateway storage-migrate-native \
     --state-dir <dir> [--apply] [--scratch-dir <dir>] [--mob-store <path>] \
     [--continuity-export <file>] [--discard-bodyless <session id>]... [--json]\n\
     One-way migration of a 0.9.3 state directory (a gateway's, or an \
     application's that embeds the runtime builder) onto Meerkat's \
     native session and identity stores. Stop every process that uses the \
     directory first: a process hosting a runtime is refused, and while the \
     census copies the databases every store operation of any other process \
     fails.\n\
     A directory already in the native layout has nothing to migrate.\n\
     A dry run (the default) runs the census: it classifies every session by \
     comparing runtime.sqlite with the session projection, on scratch \
     copies, and changes no database in the state directory (a read-only \
     open of a WAL database may leave its empty -wal and -shm files, and the \
     maintenance fence empty *.mpresence lock files beside the databases).\n\
     --apply carries out a clean census: it backs up runtime.sqlite and each \
     projection database beside them (registered *.pre-* backups the storage \
     doctor lists), converts runtime.sqlite in place onto Meerkat's native \
     session store, imports each session only the projection holds, writes \
     the first-boot manifest of the identities (with a registered copy \
     beside it), and retires the projection: sessions.sqlite3 becomes a \
     retired stamp that 0.9.3 refuses, and continuity.sqlite3 keeps its \
     identity records without session rows. Every step is journaled: a run \
     that stopped part way leaves its journal, a 0.9.4 runtime refuses to \
     start on the directory, and running --apply again finishes it once \
     Core has claimed runtime.sqlite for the conversion, or starts over with \
     a new census before that.\n\
     The scratch copies go in a temporary directory beside the state \
     directory (in its parent), or under --scratch-dir, and are removed \
     when the run ends. A run that is killed leaves that directory behind \
     (.meta-storage-migrate-native-*).\n\
     The mob store is <dir>/event_log.sqlite3 when present. An application \
     that kept its durable mob store under another name or elsewhere names it \
     with --mob-store; a directory holding another store's composition \
     manifest is refused until --mob-store names that store.\n\
     A host whose sessions a continuity provider held passes the file the \
     continuity export scripts wrote with --continuity-export, and as \
     --state-dir either a new directory or the host's own state directory \
     (which holds its runtime.sqlite and no local projection). The census \
     then compares the export with Core's sessions and each listed identity \
     with the mob storage.\n\
     A session whose WholeBlob authority in runtime.sqlite references a \
     missing body cannot be loaded by any release and refuses the census; \
     --discard-bodyless <session id> (repeatable) lets --apply discard that \
     authority after its backup.\n\
     Exit codes: 0 clean, 1 refusals, 2 usage error.";

/// Maintenance verb: `meta_gateway storage-migrate-native`.
fn run_storage_migrate_native(args: &[String]) -> i32 {
    let mut state_dir: Option<PathBuf> = None;
    let mut scratch_dir: Option<PathBuf> = None;
    let mut mob_store: Option<PathBuf> = None;
    let mut continuity_export: Option<PathBuf> = None;
    let mut discard_bodyless: Vec<String> = Vec::new();
    let mut apply = false;
    let mut json = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--state-dir" => match iter.next() {
                Some(value) => state_dir = Some(PathBuf::from(value)),
                None => {
                    eprintln!("--state-dir requires a directory\n{STORAGE_MIGRATE_NATIVE_USAGE}");
                    return 2;
                }
            },
            "--scratch-dir" => match iter.next() {
                Some(value) => scratch_dir = Some(PathBuf::from(value)),
                None => {
                    eprintln!("--scratch-dir requires a directory\n{STORAGE_MIGRATE_NATIVE_USAGE}");
                    return 2;
                }
            },
            "--mob-store" => match iter.next() {
                Some(value) => mob_store = Some(PathBuf::from(value)),
                None => {
                    eprintln!("--mob-store requires a path\n{STORAGE_MIGRATE_NATIVE_USAGE}");
                    return 2;
                }
            },
            "--continuity-export" => match iter.next() {
                Some(value) => continuity_export = Some(PathBuf::from(value)),
                None => {
                    eprintln!(
                        "--continuity-export requires a file\n{STORAGE_MIGRATE_NATIVE_USAGE}"
                    );
                    return 2;
                }
            },
            "--discard-bodyless" => match iter.next() {
                Some(value) => discard_bodyless.push(value.clone()),
                None => {
                    eprintln!(
                        "--discard-bodyless requires a session id\n{STORAGE_MIGRATE_NATIVE_USAGE}"
                    );
                    return 2;
                }
            },
            "--apply" => apply = true,
            "--json" => json = true,
            "--help" | "-h" => {
                println!("{STORAGE_MIGRATE_NATIVE_USAGE}");
                return 0;
            }
            other => {
                eprintln!("unknown argument {other:?}\n{STORAGE_MIGRATE_NATIVE_USAGE}");
                return 2;
            }
        }
    }
    let Some(state_dir) = state_dir else {
        eprintln!("--state-dir is required\n{STORAGE_MIGRATE_NATIVE_USAGE}");
        return 2;
    };
    let mode = if apply {
        meerkat_meta::MigrateMode::Apply
    } else {
        meerkat_meta::MigrateMode::DryRun
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("failed to start the migration runtime: {error}");
            return 1;
        }
    };
    let mut request =
        meerkat_meta::storage_migrate_native::NativeMigrateRequest::new(&state_dir, mode);
    if let Some(scratch_dir) = scratch_dir {
        request = request.with_scratch_dir(scratch_dir);
    }
    if let Some(mob_store) = mob_store {
        request = request.with_mob_store(mob_store);
    }
    if let Some(continuity_export) = continuity_export {
        request = request.with_continuity_export(continuity_export);
    }
    for session_id in discard_bodyless {
        request = request.with_discard_bodyless(session_id);
    }
    let report =
        runtime.block_on(meerkat_meta::storage_migrate_native::migrate_state_dir_native(&request));
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("failed to serialize the migration report: {error}");
                return 1;
            }
        }
    } else {
        print!("{}", native_migrate_report_text(&report));
    }
    i32::from(report.has_refusals())
}

fn native_migrate_report_text(
    report: &meerkat_meta::storage_migrate_native::NativeMigrateReport,
) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    let mode = match report.mode {
        meerkat_meta::MigrateMode::Apply => "apply",
        _ => "dry-run",
    };
    let shape = report
        .shape
        .map(|shape| format!("{shape:?}"))
        .unwrap_or_else(|| "unknown".to_owned());
    let _ = writeln!(
        out,
        "Native storage migration ({mode}) of {} (shape: {shape}):",
        report.state_dir.display()
    );
    if let Some(layout) = &report.layout {
        let _ = writeln!(out, "  layout: {layout}");
    }
    if let Some(mob_storage) = &report.mob_storage {
        let _ = writeln!(out, "  mob storage: {mob_storage}");
    }
    if let Some(export) = &report.continuity_export {
        let _ = writeln!(
            out,
            "  continuity export: {} ({:?}; written by {}; {} entries, {} ready; entries_sha256 {})",
            export.path.display(),
            export.mode,
            export.writer,
            export.entries,
            export.ready,
            export.entries_sha256
        );
    }
    for row in &report.sessions {
        let verdict = if row.admitted { "ok" } else { "REFUSED" };
        let identities = if row.identities.is_empty() {
            String::new()
        } else {
            format!(" [{}]", row.identities.join(", "))
        };
        let _ = writeln!(
            out,
            "  {verdict} {:?} {}{identities}: {}",
            row.class, row.session_id, row.detail
        );
        if let Some(effect) = &row.apply_effect {
            let _ = writeln!(out, "      on --apply: {effect}");
        }
        if let Some(action) = &row.action {
            let _ = writeln!(out, "      action: {action}");
        }
    }
    for (class, count) in report.class_counts() {
        let _ = writeln!(out, "  {class}: {count}");
    }
    let _ = writeln!(out, "  identity census: {:?}", report.identity_census);
    for row in &report.identities {
        let verdict = if row.admitted { "ok" } else { "REFUSED" };
        let _ = writeln!(
            out,
            "  {verdict} {:?} {}: {}",
            row.class, row.identity, row.detail
        );
        if let Some(action) = &row.action {
            let _ = writeln!(out, "      action: {action}");
        }
    }
    for row in &report.first_boot {
        let _ = writeln!(out, "  first boot: {row:?}");
    }
    if let Some(applied) = &report.applied {
        let _ = writeln!(
            out,
            "  applied{}: {} runtime(s) seeded from their committed bodies, {} converted from \
             session rows",
            if applied.resumed {
                " (finished an interrupted run)"
            } else if applied.restarted {
                " (started over: an interrupted run had not started converting runtime.sqlite)"
            } else {
                ""
            },
            applied.runtimes_seeded,
            applied.runtimes_derived
        );
        for imported in &applied.imported {
            let _ = writeln!(
                out,
                "  imported: {} (row {:?}, crossing {:?}, activation {:?})",
                imported.session_id, imported.row, imported.crossing, imported.activation
            );
        }
        if let Some(digest) = &applied.first_boot_manifest_sha256 {
            let _ = writeln!(out, "  first-boot manifest written: rows_sha256 {digest}");
        }
        for retired in &applied.retired {
            let _ = writeln!(out, "  retired: {retired}");
        }
        for discarded in &applied.discarded {
            let leftovers = discarded
                .leftover_rows
                .iter()
                .map(|(table, rows)| format!("{table}: {rows}"))
                .collect::<Vec<_>>();
            let _ = writeln!(
                out,
                "  discarded the body-less WholeBlob authority of session {} (runtime {}); rows \
                 Core keeps for it: {}",
                discarded.session_id,
                discarded.runtime_id,
                if leftovers.is_empty() {
                    "none".to_owned()
                } else {
                    leftovers.join(", ")
                }
            );
        }
        for backup in &applied.backups {
            let _ = writeln!(out, "  backup: {}", backup.display());
        }
    }
    if matches!(
        report.layout,
        Some(meerkat_meta::storage_migrate_native::NativeLayoutStatus::Native)
    ) {
        let _ = writeln!(out, "Nothing to migrate.");
    } else if report.applied.is_some() && report.refusals.is_empty() {
        let _ = writeln!(out, "Applied: the directory is in the native layout.");
    } else if report.refusals.is_empty() {
        let _ = writeln!(out, "Clean: every session is admitted.");
    } else {
        let _ = writeln!(out, "Refused:");
        for refusal in &report.refusals {
            let _ = writeln!(out, "  {refusal:?}");
            for remedy in native_refusal_remedies(&report.state_dir, refusal) {
                let _ = writeln!(out, "      remedy: {remedy}");
            }
        }
    }
    out
}

/// The step the text report names under a refusal the operator answers
/// with a flag or a file.
fn native_refusal_remedies(
    state_dir: &Path,
    refusal: &meerkat_meta::storage_migrate_native::NativeMigrateRefusal,
) -> Vec<String> {
    use meerkat_meta::storage_migrate_native::NativeMigrateRefusal;
    match refusal {
        NativeMigrateRefusal::MobStoreUnnamed { manifests } => manifests
            .iter()
            .map(|manifest| {
                let store = manifest
                    .strip_suffix(".composition.json")
                    .unwrap_or(manifest);
                format!("pass --mob-store {}", state_dir.join(store).display())
            })
            .collect(),
        NativeMigrateRefusal::MobStoreManifestWithoutStore { store, .. } => vec![format!(
            "restore {}, or pass --mob-store <path> naming where that store is now",
            store.display()
        )],
        NativeMigrateRefusal::SpellingTwins { files, .. } => vec![format!(
            "two spellings of one database ({}): run `meta_gateway storage-migrate --state-dir {} \
             --apply` first, which resolves them",
            files.join(", "),
            state_dir.display()
        )],
        NativeMigrateRefusal::UnrecognizedSessionDatabase { file } => vec![format!(
            "run `meta_gateway storage-migrate --state-dir {dir} --session-db {dir}/{file} \
             --apply` before anything else; if a 0.9.4 runtime has already used the directory, \
             that step refuses and the file has to be moved out of the state directory",
            dir = state_dir.display()
        )],
        NativeMigrateRefusal::DiscardNotBodiless { session_id } => vec![format!(
            "the census found no body-less WholeBlob authority for session {session_id}: drop \
             it from --discard-bodyless"
        )],
        NativeMigrateRefusal::NoProjection => vec![format!(
            "if 0.9.3 ever ran with store_path naming a file, run `meta_gateway storage-migrate \
             --state-dir {} --session-db <file> --apply` first",
            state_dir.display()
        )],
        NativeMigrateRefusal::MigrationJournalUnreadable { .. } => vec![format!(
            "restore runtime.sqlite and each projection file in {} from their \
             *.pre-*.native-migration backups, then remove the journal; removing the journal \
             alone leaves a directory neither release reads",
            state_dir.display()
        )],
        _ => Vec::new(),
    }
}

const STORAGE_DECLARE_RESTORE_USAGE: &str = "usage: meta_gateway storage-declare-restore --state-dir <dir> \
     [--witness-dir <dir>] [--apply] [--json]\n\
     Declare that the WorkGraph store of one Meta state directory was put back from an older \
     copy. For a host that opted in to the WorkGraph attention ledger: run it once, after the \
     files are in place and before a gateway starts on them. It raises the ledger's epoch, so \
     nothing recorded before it starts an attention turn until an operator reconciles it.\n\
     --witness-dir is the host's continuity witness directory (the value of [tools] \
     workgraph_attention_continuity_witness_dir): with it the declaration seats the witness on \
     the ledger again; without it the epoch is raised and no witness is seated, and a host that \
     keeps a witness starts nothing from the ledger.\n\
     Dry-run by default: a dry run declares NOTHING; --apply declares. Refuses a directory a \
     runtime is using. Running it again declares again.\n\
     Exit codes: 0 declared or nothing to declare, 1 refused or not completed, 2 usage error.";

/// Maintenance verb: `meta_gateway storage-declare-restore`.
fn run_storage_declare_restore(args: &[String]) -> i32 {
    use meerkat_meta::workgraph_restore::{DeclareRestoreOutcome, DeclaredWitness};

    let mut state_dir: Option<PathBuf> = None;
    let mut witness_dir: Option<PathBuf> = None;
    let mut apply = false;
    let mut json = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--state-dir" => match iter.next() {
                Some(value) => state_dir = Some(PathBuf::from(value)),
                None => {
                    eprintln!("--state-dir requires a directory\n{STORAGE_DECLARE_RESTORE_USAGE}");
                    return 2;
                }
            },
            "--witness-dir" => match iter.next() {
                Some(value) => witness_dir = Some(PathBuf::from(value)),
                None => {
                    eprintln!(
                        "--witness-dir requires a directory\n{STORAGE_DECLARE_RESTORE_USAGE}"
                    );
                    return 2;
                }
            },
            "--apply" => apply = true,
            "--json" => json = true,
            "--help" | "-h" => {
                println!("{STORAGE_DECLARE_RESTORE_USAGE}");
                return 0;
            }
            other => {
                eprintln!("unknown argument {other:?}\n{STORAGE_DECLARE_RESTORE_USAGE}");
                return 2;
            }
        }
    }
    let Some(state_dir) = state_dir else {
        eprintln!("--state-dir is required\n{STORAGE_DECLARE_RESTORE_USAGE}");
        return 2;
    };
    let report = meerkat_meta::workgraph_restore::declare_workgraph_restore(
        &state_dir,
        witness_dir.as_deref(),
        apply,
    );
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("failed to serialize the declare-restore report: {error}");
                return 1;
            }
        }
    } else {
        let mode = if apply { "apply" } else { "dry-run" };
        println!(
            "Storage declare-restore ({mode}) over {}:",
            report.state_dir.display()
        );
        println!("  store: {}", report.store.display());
        match &report.witness_dir {
            Some(directory) => println!("  witness directory: {}", directory.display()),
            None => println!("  witness directory: none given"),
        }
        match &report.outcome {
            DeclareRestoreOutcome::NoStore => {
                println!("  nothing to declare: the directory holds no WorkGraph store.");
            }
            DeclareRestoreOutcome::WouldDeclare => {
                println!(
                    "  NOTHING IS DECLARED (dry run). The directory holds a WorkGraph store and \
                     no runtime is using it; run again with --apply to declare the restore."
                );
            }
            DeclareRestoreOutcome::NoLedger => {
                println!(
                    "  nothing to declare: the store holds no attention ledger, so it holds no \
                     record of a start. Nothing was written to it."
                );
            }
            DeclareRestoreOutcome::Declared { epoch, witness } => {
                println!(
                    "  declared: the attention ledger's epoch is now {epoch}. Nothing recorded \
                     before this run starts an attention turn until it is reconciled."
                );
                match witness {
                    DeclaredWitness::Seated => println!(
                        "  the continuity witness is seated on the ledger at the new epoch."
                    ),
                    DeclaredWitness::NotGiven => println!(
                        "  NO WITNESS IS SEATED (no --witness-dir). A host that keeps a \
                         continuity witness starts nothing from this ledger until the restore \
                         is declared with its witness directory."
                    ),
                    _ => println!("  witness: {witness:?}"),
                }
            }
            DeclareRestoreOutcome::Refused { reason } => {
                println!("  refused, nothing was written to the store: {reason}");
            }
            DeclareRestoreOutcome::Incomplete { reason } => {
                println!(
                    "  NOT COMPLETED: {reason}. The ledger may hold the raised epoch with no \
                     witness seated; it starts nothing. Run the command again."
                );
            }
            _ => println!("  {:?}", report.outcome),
        }
    }
    i32::from(report.is_failure())
}

const STORAGE_PRUNE_USAGE: &str = "usage: meta_gateway storage-prune --state-dir <dir> \
     [--apply] [--older-than-days N] [--json]\n\
     Lifecycle of registered maintenance artifacts (`*.pre-*` backups, \
     `*.corrupt-*` quarantines) under one Meta state directory. Never \
     touches anything outside those naming patterns.\n\
     Dry-run by default; --apply deletes artifacts at least \
     --older-than-days old (default 30; 0 = all).\n\
     Exit codes: 0 clean, 1 delete failures, 2 usage error.";

/// Maintenance verb: `meta_gateway storage-prune`.
fn run_storage_prune(args: &[String]) -> i32 {
    let mut state_dir: Option<PathBuf> = None;
    let mut older_than_days: u64 = 30;
    let mut apply = false;
    let mut json = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--state-dir" => match iter.next() {
                Some(value) => state_dir = Some(PathBuf::from(value)),
                None => {
                    eprintln!("--state-dir requires a directory\n{STORAGE_PRUNE_USAGE}");
                    return 2;
                }
            },
            "--older-than-days" => match iter.next().map(|value| value.parse::<u64>()) {
                Some(Ok(days)) => older_than_days = days,
                _ => {
                    eprintln!("--older-than-days requires a number\n{STORAGE_PRUNE_USAGE}");
                    return 2;
                }
            },
            "--apply" => apply = true,
            "--json" => json = true,
            "--help" | "-h" => {
                println!("{STORAGE_PRUNE_USAGE}");
                return 0;
            }
            other => {
                eprintln!("unknown argument {other:?}\n{STORAGE_PRUNE_USAGE}");
                return 2;
            }
        }
    }
    let Some(state_dir) = state_dir else {
        eprintln!("--state-dir is required\n{STORAGE_PRUNE_USAGE}");
        return 2;
    };
    let mode = if apply {
        meerkat_meta::MigrateMode::Apply
    } else {
        meerkat_meta::MigrateMode::DryRun
    };
    let report = meerkat_meta::prune_state_dir(&state_dir, older_than_days, mode);
    if json {
        match serde_json::to_string_pretty(&report) {
            Ok(text) => println!("{text}"),
            Err(error) => {
                eprintln!("failed to serialize prune report: {error}");
                return 1;
            }
        }
    } else {
        let mode = if apply { "apply" } else { "dry-run" };
        println!(
            "Storage prune ({mode}, older than {} day(s)) over {}:",
            report.older_than_days,
            report.state_dir.display()
        );
        if report.artifacts.is_empty() {
            println!("No registered maintenance artifacts found.");
        }
        for artifact in &report.artifacts {
            let action = match artifact.action {
                meerkat_meta::PruneAction::WouldDelete => "would delete",
                meerkat_meta::PruneAction::Deleted => "deleted",
                meerkat_meta::PruneAction::Kept => "kept (younger than threshold)",
                meerkat_meta::PruneAction::DeleteFailed => "DELETE FAILED",
                _ => "unknown",
            };
            println!(
                "  {}  {} bytes, {} day(s) old — {action}",
                artifact.path.display(),
                artifact.bytes,
                artifact.age_days
            );
        }
        for error in &report.errors {
            println!("error: {error}");
        }
        println!("storage prune: {} error(s)", report.errors.len());
    }
    i32::from(report.has_errors())
}

/// Launch-time (argv) inputs `run` resolves against the init params. An init
/// param wins where both name the same thing; the environment
/// (`META_HTTP_LISTEN_ADDR`, `META_HTTP_ALLOW_REMOTE`) sits below both.
struct GatewayLaunchArgs {
    control_listen: Option<ControlListenAddr>,
    /// `--http-listen HOST:PORT`.
    http_listen: Option<SocketAddr>,
    /// `--allow-remote`.
    allow_remote: bool,
    /// `--allow-flow-editor-host-deploy`: the runtime-mounted Flow Editor may
    /// run `rkat` on this host for callers that no enforced access controller
    /// governs. Launch-only, and part of the resume key.
    flow_editor_host_deploy: bool,
    /// `--resume-from-registry`: answer the launch `resumed` from the runtime
    /// registry when it lists a runtime under this launch's resume key whose
    /// listener answers. Without it no launch reports a registry entry: it
    /// goes on to bind and start. A flag only (no init param, no environment
    /// variable), and not part of the resume key.
    resume_from_registry: bool,
    /// The host's limits on its members' shell processes, read at launch
    /// from the four operational variables.
    shell_limits: meerkat::ShellHostLimits,
}

fn main() {
    // SAFETY: the first statement of main: no other thread exists yet and
    // nothing has used SQLite, as the switch requires.
    #[allow(unsafe_code)]
    let _ = unsafe { meerkat_sqlite::disable_memory_statistics_at_process_start() };
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!(
            "meta_gateway {} (meerkat-meta console/HTTP gateway)",
            env!("CARGO_PKG_VERSION")
        );
        return;
    }
    // Writes the MCP Apps sandbox proxy this binary embeds and exits: no
    // tracing, no init request, no runtime.
    if let Some(code) = meerkat_meta::gateway_composition::write_mcp_apps_sandbox_arg(&args) {
        std::process::exit(code);
    }
    // Install the tracing subscriber FIRST — before the maintenance verbs,
    // not just before the gateway boot. The storage verbs drive the same
    // migration code whose progress reports through tracing; dispatching
    // them ahead of this init dropped every progress line, and a 2026-07
    // production deploy was aborted because a supervisor read the
    // silent-but-working migration as a hang. Also (downstream asks K1/K2):
    // without any init, runtime failures, console internal-error logs, and
    // the schedule claim watchdog's stall diagnosis all vanish on the child
    // gateways their app spawns. Stderr, never stdout: stdout carries the
    // init JSON handshake and the verbs' report output.
    //
    // Default: this crate's own targets at INFO, dependencies at WARN;
    // RUST_LOG overrides everything. Shared with rpc_gateway so the two
    // gateways cannot drift on observability posture.
    meerkat_meta::gateway_composition::init_gateway_tracing(GATEWAY_TRACING_TARGET);
    if args.first().map(String::as_str) == Some("storage-migrate") {
        std::process::exit(run_storage_migrate(&args[1..]));
    }
    if args.first().map(String::as_str) == Some("storage-prune") {
        std::process::exit(run_storage_prune(&args[1..]));
    }
    if args.first().map(String::as_str) == Some("storage-adopt-predecessor") {
        std::process::exit(run_storage_adopt_predecessor(&args[1..]));
    }
    if args.first().map(String::as_str) == Some("storage-migrate-native") {
        std::process::exit(run_storage_migrate_native(&args[1..]));
    }
    if args.first().map(String::as_str) == Some("identity-reset") {
        std::process::exit(run_identity_reset(&args[1..]));
    }
    if args.first().map(String::as_str) == Some("identity-census") {
        std::process::exit(run_identity_census(&args[1..]));
    }
    if args.first().map(String::as_str) == Some("storage-declare-restore") {
        std::process::exit(run_storage_declare_restore(&args[1..]));
    }
    if args.first().map(String::as_str) == Some("storage-reconcile-attention") {
        std::process::exit(
            meerkat_meta::workgraph_reconcile::run_storage_reconcile_attention(&args[1..]),
        );
    }
    // Predecessor environment variables would be silently ignored by this
    // build; refuse instead (the maintenance verbs above stay usable).
    if let Err(error) = meerkat_meta::storage_predecessor::refuse_predecessor_environment() {
        eprintln!("{error}");
        print_json_line(&init_error(Value::Null, -32603, error.to_string()));
        std::process::exit(2);
    }
    // The host's limits on its members' shell processes, from the four
    // operational variables. A variable that is set to something the host
    // cannot take is refused here, as a predecessor variable is: it is never
    // ignored and never replaced by the default.
    let shell_limits = match meerkat::ShellHostLimits::from_host_environment() {
        Ok(limits) => limits,
        Err(refusal) => {
            eprintln!("{refusal}");
            print_json_line(&init_error(Value::Null, -32603, refusal.to_string()));
            std::process::exit(2);
        }
    };
    // --control-listen <tcp://host:port | uds:///path>: bind the cross-mob
    // control listener so remote gateways can wire/unwire/inject/lookup
    // members of this runtime. Validated here so a typo is a launch error,
    // not a silently ignored flag.
    let control_listen = match meerkat_meta::gateway_composition::parse_control_listen_arg(&args) {
        Ok(value) => value,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    // --http-listen HOST:PORT / --allow-remote: the HTTP listener's bind
    // address and the exposure acknowledgement a non-loopback bind needs.
    // Init params win over these; META_HTTP_LISTEN_ADDR and
    // META_HTTP_ALLOW_REMOTE sit below them. Validated here so a typo is a
    // launch error, not a silently ignored flag.
    let http_listen = match meerkat_meta::gateway_composition::parse_http_listen_arg(&args) {
        Ok(value) => value,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    let allow_remote = args.iter().any(|arg| arg == "--allow-remote");
    let flow_editor_host_deploy = args
        .iter()
        .any(|arg| arg == "--allow-flow-editor-host-deploy");
    // --resume-from-registry: see `GatewayLaunchArgs::resume_from_registry`.
    let resume_from_registry = args.iter().any(|arg| arg == "--resume-from-registry");
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "meta_gateway starting (console/HTTP gateway)"
    );
    // The limits in force, as every member session's factory is given them.
    tracing::info!("{shell_limits}");
    // Deep worker stacks for the generated machine-authority apply path; the
    // builder is shared with rpc_gateway, the failure reporting is not (this
    // binary's parent reads a JSON-RPC handshake on stdout).
    let runtime = match meerkat_meta::gateway_composition::gateway_tokio_runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            let response = init_error(Value::Null, -32603, error.to_string());
            print_json_line(&response);
            std::process::exit(1);
        }
    };
    if let Err(error) = runtime.block_on(Box::pin(run(GatewayLaunchArgs {
        control_listen,
        http_listen,
        allow_remote,
        flow_editor_host_deploy,
        resume_from_registry,
        shell_limits,
    }))) {
        // A refusal `run()` already answered on the request id must not be
        // followed by a second, id-less reply.
        if error.downcast_ref::<InitReplied>().is_none() {
            tracing::error!(error = %format!("{error:#}"), "gateway startup failed");
            let response = init_error(Value::Null, -32603, error.to_string());
            print_json_line(&response);
        }
        std::process::exit(1);
    }
}

/// Which `select!` branch ended `run()`: the `reason=` token of the "run loop
/// ended" log line. Named so an operator can tell a supervisor's signal from
/// a server-task death from a crash, which leaves no such line (only the
/// panic hook's ERROR, or nothing at all when the process was killed from
/// outside).
enum RunEnd {
    /// The HTTP server task ended on its own; the outcome says whether
    /// cleanly. Abnormal outcomes are logged at ERROR and fail `run()`.
    HttpServer(meerkat_meta::gateway_composition::GatewayHttpDrainOutcome),
    /// The stdin guard returned. It parks forever after EOF, so this branch
    /// is not expected to fire; it is named rather than silently absorbed.
    StdinGuard,
    /// SIGINT or SIGTERM.
    Signal(ShutdownSignal),
}

impl RunEnd {
    /// The `reason=` token.
    fn reason(&self) -> &'static str {
        match self {
            Self::HttpServer(_) => "http_server_ended",
            Self::StdinGuard => "stdin_guard_ended",
            Self::Signal(_) => "signal",
        }
    }

    /// The signal that ended the loop, when one did.
    fn signal(&self) -> Option<ShutdownSignal> {
        match self {
            Self::Signal(signal) => Some(*signal),
            Self::HttpServer(_) | Self::StdinGuard => None,
        }
    }
}

async fn run(launch: GatewayLaunchArgs) -> anyhow::Result<()> {
    let GatewayLaunchArgs {
        control_listen,
        http_listen: http_listen_flag,
        allow_remote: allow_remote_flag,
        flow_editor_host_deploy,
        resume_from_registry,
        shell_limits,
    } = launch;
    let stdin = tokio::io::stdin();
    let mut reader = BufReader::new(stdin);
    let mut init_line = String::new();
    if reader.read_line(&mut init_line).await? == 0 {
        return Err(anyhow!("stdin closed before init request"));
    }

    let (request_id, params) = match parse_init_request(init_line.trim()) {
        Ok(value) => value,
        Err(refusal) => {
            let data = refusal.data();
            return Err(refuse_init_with_data(
                &refusal.request_id,
                -32602,
                refusal.to_string(),
                data,
            ));
        }
    };

    let workspace_root = params
        .workspace_root
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let workspace_root = workspace_root.canonicalize().unwrap_or(workspace_root);
    let project_root = params
        .project_root
        .unwrap_or_else(|| workspace_root.clone());
    let project_root = project_root.canonicalize().unwrap_or(project_root);
    let context_root = params
        .context_root
        .map(|path| path.canonicalize().unwrap_or(path))
        .or_else(|| Some(project_root.clone()));
    let runtime_root = params
        .runtime_root
        .unwrap_or_else(|| workspace_root.clone());
    let runtime_root = runtime_root.canonicalize().unwrap_or(runtime_root);
    let store_path = params
        .store_path
        .unwrap_or_else(|| runtime_root.join("state"));
    let store_path =
        meerkat_meta::storage_layout::canonicalize_storage_root(&store_path).map_err(|error| {
            refuse_init(
                &request_id,
                -32602,
                format!(
                    "cannot resolve store_path {}: {error}",
                    store_path.display()
                ),
            )
        })?;
    // The path authority for this boot: the state dir (a `store_path` with a
    // file extension is the explicit session-DB override escape hatch) plus
    // the XDG gateway home (runtime registry + peer key).
    let gateway_home = meerkat_meta::storage_layout::default_gateway_home().map_err(|error| {
        refuse_init(
            &request_id,
            -32603,
            format!("resolve gateway state directory: {error}"),
        )
    })?;
    let layout = MetaStorageLayout::standalone_from_store_path(&store_path, gateway_home.clone());
    meerkat_meta::native_startup::refuse_session_database_override(&layout).map_err(|error| {
        refuse_init(
            &request_id,
            meerkat_meta::STORAGE_RESOLUTION_CODE,
            error.to_string(),
        )
    })?;
    // The members' file tools are rooted at the project root. The gateway
    // starts only where that root is apart from every directory the launch
    // keeps its state in.
    let kept = [
        (
            "the state directory (store_path)",
            Some(layout.state_dir().to_path_buf()),
        ),
        (
            "the gateway home",
            layout.gateway_home().map(Path::to_path_buf),
        ),
        (
            "the provider credentials root (provider_credentials_root)",
            params.provider_credentials_root.clone(),
        ),
    ];
    for (what, directory) in kept {
        if let Some(directory) = directory
            && let Some((root, directory)) =
                meerkat_meta::gateway_composition::tools_root_in_state(&project_root, &directory)
        {
            return Err(refuse_init(
                &request_id,
                -32602,
                format!(
                    "init params: the members' file tools are rooted at {}, the project root \
                     (the workspace root when no project_root is given), and that directory is \
                     {what} {} or lies inside it. The gateway keeps that directory out of the \
                     file tools' reach, so the two must be apart: set project_root to a \
                     directory outside it, or move that directory so that it is not the \
                     project root and does not contain it",
                    root.display(),
                    directory.display()
                ),
            ));
        }
    }
    let persistent_sessions = params.persistent_sessions.unwrap_or(false);
    // Whether this state directory was in use before this start: the durable
    // mob store's file is there now, before any store opens. Read here,
    // because every later moment finds the file this start itself made. A
    // launch without persistent sessions keeps its mob in memory, and the
    // question has no such answer. It is read for the report of the trust
    // this start is missing and decides nothing.
    let mob_store_was_there = persistent_sessions && layout.event_log_db().exists();
    let provider_credentials_root = params.provider_credentials_root.clone();
    // Host-level compaction policy: validated once here so a typo or a zero
    // threshold is an init error, not a dead knob or a compaction storm.
    let compaction_policy = params
        .compaction
        .as_ref()
        .map(|value| {
            meerkat_meta::parse_compaction_policy(value).map_err(|error| {
                refuse_init(
                    &request_id,
                    -32602,
                    format!("init params: compaction {error}"),
                )
            })
        })
        .transpose()?;
    // The scoped tool grants' maximum lifetime, checked at parse; the
    // runtime takes it as its grant policy once the runtime exists.
    let tool_grant_options = meerkat_meta::tool_grant_options::ToolGrantLaunchOptions::parse(
        params.tool_grants.as_ref(),
        "tool_grants",
    )
    .map_err(|error| refuse_init_with_data(&request_id, -32602, error.to_string(), error.data()))?;
    // The console log's retention, checked at parse; the runtime takes it
    // once its console log store is installed.
    let console_log_retention = params
        .console_log
        .as_ref()
        .map(|value| meerkat_meta::ConsoleLogRetention::from_launch_options(value, "console_log"))
        .transpose()
        .map_err(|refusal| refuse_init(&request_id, -32602, format!("init params: {refusal}")))?
        .flatten();
    // The origins of other gateways' Console pages that may read this
    // gateway's Console routes, checked at parse; the runtime takes the list
    // before its console routers are built.
    let console_allowed_origins =
        meerkat_meta::ConsoleAllowedOrigins::from_json(params.console_allowed_origins.as_ref())
            .map_err(|refusal| {
                refuse_init(
                    &request_id,
                    -32602,
                    format!("init params: console_allowed_origins: {refusal}"),
                )
            })?;
    // Doctrine default: the identity substrate is ON. `identity_first: false`
    // remains as a one-release opt-out for deployments that need the pure
    // mob-plane console back (changelog-flagged).
    let identity_first = params.identity_first.unwrap_or(true);
    // Mob announcements compose through the one composition every surface
    // shares: the member tool bundle goes on the persistent mob spec, and the
    // owner attaches after the identity-first attachment. The options keep
    // the default peer request window: this gateway's control listener
    // serves keyed injects with it. The parsed configuration is kept beside
    // the composition: it joins the registry's resume key.
    let announcement_config = match params.mob_announcements.as_ref() {
        Some(value) => meerkat_meta::mob_announcements::parse_options(value, "mob_announcements")
            .map_err(|error| anyhow!("{error}"))?,
        None => None,
    };
    let announcements = announcement_config
        .clone()
        .map(meerkat_meta::mob_announcements::AnnouncementComposition::new)
        .transpose()
        .map_err(|error| anyhow!("mob_announcements: {error}"))?;
    let identity_roster_seed = params.identity_roster.clone().unwrap_or_default();
    let role_migration_declarations = params.role_migrations.clone().unwrap_or_default();
    let realm = params.realm.as_deref();
    let isolated = params.isolated.unwrap_or(false);
    // The register's member tools are the host's own choice: off unless the
    // init parameter turns them on.
    let work_register_tools = params.work_register_tools.unwrap_or(false);
    let _surface = params.surface.unwrap_or_else(|| "tux".to_string());
    let runtime_profile = params
        .runtime_profile
        .unwrap_or_else(|| "tux-auto".to_string());
    let console_read_only = match params.console_read_only {
        Some(value) => value,
        None => env_bool("META_CONSOLE_READ_ONLY")?.unwrap_or(false),
    };
    let console_nested_mobs = resolve_console_nested_mob_listing(
        params.console_list_nested_mobs,
        std::env::var(CONSOLE_LIST_NESTED_MOBS_ENV).ok().as_deref(),
    )?;
    let console_mcp = resolve_console_mcp(
        params.console_mcp,
        std::env::var(CONSOLE_MCP_ENV).ok().as_deref(),
    )?;
    // HTTP listener: init param > --http-listen > META_HTTP_LISTEN_ADDR >
    // loopback on an ephemeral port. Resolved before the resume lookup so the
    // address joins the resume key and the exposure gate runs on every
    // launch, resumed or not.
    let http_listen = resolve_http_listen(
        params.http_listen.as_deref(),
        http_listen_flag,
        std::env::var("META_HTTP_LISTEN_ADDR").ok().as_deref(),
    )
    .map_err(|error| {
        refuse_init(
            &request_id,
            -32602,
            format!("init params: http_listen: {error}"),
        )
    })?;
    let allow_remote = match params.allow_remote {
        Some(value) => value,
        None => allow_remote_flag || env_bool("META_HTTP_ALLOW_REMOTE")?.unwrap_or(false),
    };
    let declared_public_base_url = params
        .http_public_base_url
        .as_deref()
        .map(meerkat_meta::gateway_composition::parse_http_public_base_url)
        .transpose()
        .map_err(|error| {
            refuse_init(
                &request_id,
                -32602,
                format!("init params: http_public_base_url: {error}"),
            )
        })?;
    // Exposure gate, before the registry lookup and before any bootstrap. The
    // console this binary serves is open (`runtime_decision_state` hardcodes
    // `require_app_auth: false`), so only `allow_remote` can open it; the gate
    // still reads the real decision state so the rule has one owner. The UI
    // config plays no part in the gate and is loaded later, as before.
    meerkat_meta::gateway_composition::validate_http_bind_policy(
        meerkat_meta::gateway_composition::GatewaySurface::MetaGateway,
        http_listen,
        meerkat_meta::gateway_composition::HttpBindPolicy::for_gateway(
            allow_remote,
            &runtime_decision_state(ConsoleUiConfig::default(), console_read_only),
        ),
    )
    .map_err(|error| refuse_init(&request_id, -32602, format!("init params: {error}")))?;

    let mut paths = conventional_paths(&workspace_root);
    // An explicit init param wins over the workspace convention. The
    // effective path rides `paths` so the resume fingerprint and the loader
    // below read the same file.
    if let Some(explicit) = params.meerkat_config_path.clone() {
        paths.meerkat_config_toml = Some(explicit);
    }
    // Adoption is never invisible: the convention picks up a file the operator
    // may not have written for this gateway, and its content joins the resume
    // key, so the log names the file and which door produced it.
    if let Some(path) = paths.meerkat_config_toml.as_deref() {
        let source = if params.meerkat_config_path.is_some() {
            "meerkat_config_path init param"
        } else {
            "<workspace>/.rkat/config.toml convention"
        };
        tracing::info!(
            path = %path.display(),
            source,
            "meerkat host config adopted; every agent this gateway builds starts from it"
        );
    }
    // Loaded before the registry lookup so a bad file refuses init instead of
    // resuming or creating a runtime built from `Config::default()`.
    let host_config = paths
        .meerkat_config_toml
        .as_deref()
        .map(|path| {
            meerkat_meta::gateway_composition::load_gateway_host_config(path).map_err(|error| {
                refuse_init(
                    &request_id,
                    -32602,
                    format!("init params: meerkat_config_path: {error}"),
                )
            })
        })
        .transpose()?;
    // The two keys about the WorkGraph attention ledger, from the same
    // file: the typed configuration above does not carry them.
    let host_workgraph_attention = paths
        .meerkat_config_toml
        .as_deref()
        .map(|path| {
            meerkat_meta::gateway_composition::load_gateway_host_workgraph_attention(path).map_err(
                |error| {
                    refuse_init(
                        &request_id,
                        -32602,
                        format!("init params: meerkat_config_path: {error}"),
                    )
                },
            )
        })
        .transpose()?
        .unwrap_or_default();
    let key = config_fingerprint(
        &workspace_root,
        realm,
        isolated,
        &runtime_profile,
        persistent_sessions,
        console_read_only,
        &runtime_root,
        &store_path,
        &project_root,
        context_root.as_deref(),
        compaction_policy.as_ref(),
        control_listen.as_ref(),
        http_listen,
        declared_public_base_url.as_deref(),
        &paths,
    )?;
    // The seed of the built-in default mob's id for a state directory that
    // records none: the same fingerprint without the release version, so a
    // mob created by this release keeps its id under the next one.
    let default_mob_id_seed = config_fingerprint_for_version(
        &workspace_root,
        realm,
        isolated,
        &runtime_profile,
        persistent_sessions,
        console_read_only,
        &runtime_root,
        &store_path,
        &project_root,
        context_root.as_deref(),
        compaction_policy.as_ref(),
        control_listen.as_ref(),
        http_listen,
        declared_public_base_url.as_deref(),
        &paths,
        None,
    )?;
    // The launch settings that join the key after the fingerprint; the
    // default mob id's seed takes them the same way.
    let with_launch_shape = |fingerprint: String| -> anyhow::Result<String> {
        // A launch requesting authenticated voice must not resume an older
        // open console just because its workspace/listener settings happen
        // to match.
        let shaped = if params.auth_config.is_some() || params.console_voice.is_some() {
            let auth_shape = serde_json::to_vec(&(
                &fingerprint,
                params.auth_config.as_ref(),
                params.console_voice.as_ref(),
            ))?;
            format!("{:x}", Sha256::digest(auth_shape))
        } else {
            fingerprint
        };
        Ok(resume_key_with_flow_editor_host_deploy(
            shaped,
            flow_editor_host_deploy,
        ))
    };
    // The console's listing of nested mobs joins the resume key alone: it
    // says what the console shows, and the default mob's id does not
    // follow it.
    let key = resume_key_with_console_listing(with_launch_shape(key)?, console_nested_mobs);
    let default_mob_id_seed = with_launch_shape(default_mob_id_seed)?;
    // A launch resumes only a runtime on its own credentials root. The root
    // joins the registry's resume key alone: `key` also names the discovery
    // namespace, which naming a root must not change.
    let resume_key = resume_key_with_provider_credentials_root(
        key.clone(),
        provider_credentials_root.as_deref(),
    );
    let resume_key = resume_key_with_launch_settings(
        resume_key,
        tool_grant_options,
        announcement_config.as_ref(),
        identity_first,
        work_register_tools,
        params.work_order_exchange_toml.as_deref(),
    );
    // A resumed process retains its grant declarations. Revoking, adding
    // or replacing a declaration must never select the previous process.
    // This affects only registry selection, never the mob id or graph.
    let resume_key = match std::env::var_os("META_CONSOLE_WORK_GRANTS") {
        Some(rows) => {
            let mut digest = Sha256::new();
            digest.update(resume_key.as_bytes());
            digest.update(b"\nconsole-work-grants\n");
            digest.update(rows.as_encoded_bytes());
            format!("{:x}", digest.finalize())
        }
        None => resume_key,
    };
    // A changed witness location must be checked at startup. Reusing the
    // old gateway would continue serving under its earlier writer claim.
    let resume_key = match std::env::var_os("META_WORK_REGISTER_WITNESS_DIR") {
        Some(directory) if persistent_sessions => {
            let mut digest = Sha256::new();
            digest.update(resume_key.as_bytes());
            digest.update(b"\nwork-register-witness\n");
            digest.update(directory.as_encoded_bytes());
            format!("{:x}", digest.finalize())
        }
        _ => resume_key,
    };
    // The origins the console answers cross-origin join the registry's
    // resume key alone, and only where the launch lists one: a launch with
    // `--resume-from-registry` is never answered by a runtime whose console
    // answers other origins than it asked for. The fingerprint, the
    // discovery namespace and the default mob's id do not follow the list.
    let resume_key = resume_key_with_console_allowed_origins(resume_key, &console_allowed_origins);
    // The console's MCP door joins the registry's resume key alone, and only
    // where the launch asked for it: a launch answered from the registry
    // builds no console, so it is answered only by a runtime whose own
    // launch chose the same.
    let resume_key = resume_key_with_console_mcp(resume_key, console_mcp);
    let registry_file = layout
        .registry_file()
        .ok_or_else(|| anyhow!("gateway storage layout carries no gateway home"))?;
    let mut registry = load_registry(&registry_file);

    let mut live_entries = Vec::new();
    let mut resumed_entry = None;
    for entry in registry.entries.drain(..) {
        if url_is_alive(&entry.http_base_url).await {
            if entry.key == resume_key {
                resumed_entry = Some(entry.clone());
            }
            live_entries.push(entry);
        }
    }
    registry.entries = live_entries;
    save_registry(&registry_file, &registry)?;

    // Only a launch started with `--resume-from-registry` is answered from
    // the registry. Every other launch goes on to bind and start, and nothing
    // the registry file holds reaches its init response.
    if resume_from_registry && let Some(entry) = resumed_entry {
        print_json_line(&init_response(
            request_id,
            &entry.runtime_id,
            &entry.http_base_url,
            "resumed",
            entry.control_listen_address.as_deref(),
            entry.http_public_base_url.as_deref(),
        ));
        return Ok(());
    }

    // Bind the HTTP listener before any bootstrap work and right after the
    // resume lookup: a resumed launch (one started with
    // `--resume-from-registry`) reports the live runtime's listener and
    // must not contend for its port, while a fresh launch on a fixed
    // `http_listen` may find the port taken (EADDRINUSE). Failing here costs
    // the init reply and nothing else: no runtime build and no schedule
    // executor lease left held for its full duration by a process exit. The
    // listener is served once the runtime is up (`http_binding.serve`).
    let http_binding = meerkat_meta::gateway_composition::GatewayHttpBinding::bind(http_listen)
        .await
        .map_err(|error| {
            refuse_init(
                &request_id,
                -32603,
                format!("failed to bind gateway listener {http_listen}: {error}"),
            )
        })?
        .with_advertised_base_url(declared_public_base_url);
    // One Meta runtime per state directory: a launch that opens stores in it
    // (persistent sessions, or the identity substrate) claims it first. The
    // claim is held for the rest of this run; the kernel releases it when
    // the gateway exits.
    let _state_dir_claim = if persistent_sessions || identity_first {
        Some(
            meerkat_meta::state_dir_claim::StateDirClaim::acquire(layout.state_dir()).map_err(
                |error| {
                    refuse_init(
                        &request_id,
                        meerkat_meta::STORAGE_RESOLUTION_CODE,
                        error.to_string(),
                    )
                },
            )?,
        )
    } else {
        None
    };
    // The persistent launch opens Core's stores in the state directory:
    // before any of them opens, no other process hosts runtimes there, the
    // layout is native, and identity bindings still have their runtime store.
    // Its mob storage is always the durable event log.
    if persistent_sessions {
        meerkat_meta::native_startup::refuse_unready_state_dir(
            layout.state_dir(),
            Some(&layout.event_log_db()),
        )
        .await
        .map_err(|error| {
            refuse_init(
                &request_id,
                meerkat_meta::STORAGE_RESOLUTION_CODE,
                error.to_string(),
            )
        })?;
    }
    let http_base_url = http_binding.http_base_url();
    let http_public_base_url = http_binding.advertised_base_url().map(str::to_string);

    std::env::set_current_dir(&workspace_root).ok();
    // A persistent state directory that already holds a mob names it. A
    // manifest that cannot be read is not judged here: the launch then
    // supplies its own derived id and the bootstrap refuses the manifest by
    // its own kind before any definition is compared.
    let recorded_mob_id = if persistent_sessions {
        meerkat_meta::mob_composition_manifest::recorded_definition_id(&layout.event_log_db())
            .unwrap_or_else(|error| {
                tracing::warn!(
                    %error,
                    "the state directory's composition manifest gives no mob id; \
                     the bootstrap judges it"
                );
                None
            })
    } else {
        None
    };
    let (definition, used_workspace_config) = load_definition(
        &workspace_root,
        &default_mob_id_seed,
        recorded_mob_id.as_ref(),
        &paths,
    )
    .map_err(|error| refuse_init(&request_id, -32602, error.to_string()))?;
    let console_ui = match &paths.console_toml {
        Some(path) => load_console_ui_config_from_path_for_realm(path, realm)
            .with_context(|| format!("failed to load {}", path.display()))?,
        None => ConsoleUiConfig::default(),
    };
    // The same file's `[[gateways]]` tables: the other gateways this
    // gateway's Console page reads. A list outside its form, or one that
    // names this gateway itself (a loopback name with the listener's port,
    // the address it is bound to, or its public base URL), refuses the
    // launch on the request id, with the file and the reason.
    let console_listed_gateways = match &paths.console_toml {
        Some(path) => meerkat_meta::ConsoleListedGateways::from_console_config_path(path)
            .and_then(|gateways| {
                gateways
                    .refusing_own_origin(http_binding.local_addr(), http_public_base_url.as_deref())
            })
            .map_err(|refusal| {
                refuse_init(
                    &request_id,
                    -32602,
                    format!("{} is invalid: {refusal}", path.display()),
                )
            })?,
        None => meerkat_meta::ConsoleListedGateways::none(),
    };
    let escalation_routes = match &paths.gating_toml {
        Some(path) => load_gating_escalation_routes(path)
            .with_context(|| format!("failed to load {}", path.display()))?,
        None => meerkat_meta::GatingEscalationRoutes::default(),
    };
    // Personal accounts on MCP servers (`config/mcp_accounts.toml`).
    let personal_accounts = load_personal_accounts(&paths, &definition)?;
    for origin in [
        Some(http_base_url.as_str()),
        http_public_base_url.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        console_ui
            .validate_mcp_apps_sandbox(Some(origin))
            .map_err(|error| refuse_init(&request_id, -32602, error.to_string()))?;
    }
    let runtime_id = definition.id.to_string();
    let image_generation = mob_definition_may_use_image_generation(&definition);

    // The provider credential store this launch names, opened once: every
    // agent factory below holds it in place of the process default.
    let provider_auth_persistence = provider_credentials_root
        .as_deref()
        .map(meerkat_meta::gateway_composition::open_provider_credentials_root)
        .transpose()
        .map_err(|error| {
            refuse_init(
                &request_id,
                meerkat_meta::STORAGE_RESOLUTION_CODE,
                format!("init params: provider_credentials_root: {error}"),
            )
        })?;
    // Every member factory below composes its MCP routers under this custody.
    let member_mcp_custody = meerkat_meta::MemberMcpCustody::new();
    // The persistent launch keeps the runtime's metadata and its console log
    // in the state directory, where rpc_gateway keeps them under
    // `persistent_state`: a store that does not open refuses init, never an
    // in-memory fallback.
    let console_stores = if persistent_sessions {
        Some(open_state_dir_console_stores(&layout).map_err(|message| {
            refuse_init(&request_id, meerkat_meta::STORAGE_RESOLUTION_CODE, message)
        })?)
    } else {
        None
    };
    let session_bootstrap = if persistent_sessions {
        let (
            service,
            adapter,
            binary_blob_store,
            host_blob_stores,
            schedule_host_inputs,
            workgraph,
            resolved_storage,
            committed_boundary_recoverer,
            runtime_store,
            voice_inputs,
            runtime_delivery,
            host_default_decorator,
        ) = build_persistent_session_service(
            &layout,
            runtime_root.clone(),
            project_root.clone(),
            context_root.clone(),
            image_generation,
            console_ui.mcp_apps_sandbox_url.is_some(),
            &runtime_id,
            host_config.as_ref(),
            &host_workgraph_attention,
            compaction_policy.as_ref(),
            &member_mcp_custody,
            provider_auth_persistence.clone(),
            personal_accounts.as_ref(),
            launch_named_paths(
                &workspace_root,
                &runtime_root,
                &paths,
                provider_credentials_root.as_deref(),
                &definition,
            ),
            &shell_limits,
        )?;
        if let Some(options) = tool_grant_options {
            options.apply(&adapter);
        }
        // Pair the schedule wiring with a clone of the runtime adapter so the
        // firing host can be spawned once the runtime has booted (below).
        let schedule_host_inputs =
            schedule_host_inputs.map(|(sched, registry, svc, path, binding)| {
                (sched, registry, svc, path, binding, adapter.clone())
            });
        let workgraph_service = workgraph.as_ref().map(|(service, ..)| service.clone());
        // The explicit runtime adapter must share the session service's runtime
        // persistence authority or meerkat 0.7 fails the bootstrap closed.
        // `with_session_runtime_adapter` wires the SAME adapter into the session
        // service (mirrors rpc_gateway.rs). This branch already shared via the
        // runtime_store handed to PersistentSessionService, so this is defensive;
        // the default ephemeral branch below is the one that was actually broken.
        // Persistent sessions require persistent mob state. An in-memory mob
        // storage here drops every adopted identity declaration on restart
        // while the session store faithfully survives, which presents as a
        // healthy boot with the right member count and an empty roster of
        // adoptions - the failure announces nothing.
        //
        // The launch opens its mob's store here, as every release did, so a
        // store that cannot be opened fails the launch with the store's own
        // error before anything is built over it. Nothing of this launch
        // reads the store before the bootstrap, so the open is closed again
        // at once. The launch then says where the store is: the mob set it
        // declares its mob to opens the store when the bootstrap prepares
        // the mob, creates the mob there or loads it.
        drop(
            meerkat_meta::mob_composition_manifest::persistent_mob_storage(layout.event_log_db())?,
        );
        let mut spec = MobBootstrapSpec::declared(
            definition,
            meerkat_meta::mob_composition_manifest::declared_mob_store(layout.event_log_db()),
            service,
        )
        // The config `build_persistent_session_service` gave the member
        // builder: the same producer over the same inputs.
        .with_member_model_config(Arc::new(gateway_agent_config(
            host_config.as_ref(),
            compaction_policy.as_ref(),
        )?))
        .with_member_mcp_custody(Arc::clone(&member_mcp_custody))
        .with_host_default_agent_llm_client_decorator(host_default_decorator)
        // Agent-created child mobs default to durable under this layout.
        .with_meta_storage_layout(layout.clone())
        // The SAME store handed to MeerkatMachine::persistent above.
        .with_durable_runtime_store(&runtime_store)
        // Resume-seam reads must carry the runtime store's archived
        // terminal (at 0.8.11 archive stamps the catalog/lifecycle row,
        // never the session body).
        .with_runtime_archived_terminal_authority(runtime_store)
        .with_session_runtime_adapter(adapter.clone())
        .context("failed to acquire the gateway session runtime owner")?
        .with_workgraph_service(workgraph_service.clone())
        // This is the persistent session builder's shared agent-tool slot.
        // Identity activation needs it even when console voice is absent.
        .with_runtime_delivery(runtime_delivery)
        .with_agent_mob_tools(Arc::clone(&voice_inputs.4))
        .context("failed to install gateway agent mob tools")?;
        // The launch has a schedule service: it says so before its runtime is
        // built, so that a create under a mob's id waits for the release of
        // that mob's schedules to be bound to the runtime and never goes on
        // without it.
        if schedule_host_inputs.is_some() {
            spec = spec.with_mob_schedules_declared();
        }
        spec.committed_boundary_recoverer = Some(committed_boundary_recoverer);
        // The concrete persistent session owner pins controllers for governed
        // binding (the erased MobSessionService carries no pin method).
        spec.controller_pin_source = Some(Arc::clone(&voice_inputs.0) as _);
        if let Some((_, admission_slot, state_dir, pursuit, _)) = &workgraph {
            // Durable (cross-process shareable) store: register the tool-plane
            // admission slot and the sidecar lock beside the store. The
            // launch's pursuit goes with them: the spec's WorkGraph service
            // above is the pursuit's value of it.
            spec = spec
                .with_workgraph_admission_slot(admission_slot.clone())
                .with_workgraph_admission_sidecar(state_dir)
                .with_workgraph_pursuit(pursuit.clone());
        }
        let register = workgraph.as_ref().and_then(|(.., stores)| {
            stores.gateway_register(
                spec.composition_authority,
                work_register_tools,
                layout.state_dir(),
            )
        });
        spec = spec.with_gateway_work_register(register, work_register_tools);
        spec.runtime_adapter = Some(adapter);
        spec.binary_blob_store = Some(binary_blob_store);
        spec = spec.with_host_blob_stores(host_blob_stores);
        let mut resolved_storage = resolved_storage;
        // The M4 census covered nine slots and not this one, which is why an
        // in-memory mob storage on a persistent launch was invisible to
        // healthz and the storage doctor.
        resolved_storage.slots.push(
            meerkat_meta::storage_health::StorageSlotSummary::persistent(
                "mob",
                "MobStorage(sqlite)",
            ),
        );
        spec.resolved_storage = Some(resolved_storage);
        if let Some(announcements) = announcements.as_ref() {
            // The host's own profiles name the member tool bundle; under the
            // ceiling a child mob profile mounts it by naming it in its
            // tools.bundles.
            spec = announcements.register_member_tools(spec);
        }
        (
            spec,
            schedule_host_inputs,
            workgraph_service,
            Some(voice_inputs),
        )
    } else {
        // Build the ephemeral path manually to thread project/context roots
        // into AgentFactory (MobBootstrapSpec::ephemeral doesn't accept them).
        let binary_blob_store: Arc<dyn BinaryBlobStore> = Arc::new(ObjectStoreBlobStore::memory());
        // The launch's store, and a store in memory for each mob this host
        // creates beside its launch mob: the same composition as the
        // persistent launch's.
        let host_blob_stores = meerkat_meta::HostBlobStores::in_memory(Arc::new(
            Base64BlobStoreAdapter::new(binary_blob_store.clone()),
        ));
        let blob_store: Arc<dyn meerkat_core::BlobStore> = host_blob_stores.core();
        let runtime_store: Arc<dyn meerkat_runtime::RuntimeStore> =
            Arc::new(meerkat_runtime::InMemoryRuntimeStore::new());
        let adapter = Arc::new(
            meerkat_runtime::MeerkatMachine::persistent(
                Arc::clone(&runtime_store),
                Arc::clone(&blob_store),
            )
            .context("failed to acquire the gateway runtime machine")?,
        );
        if let Some(options) = tool_grant_options {
            options.apply(&adapter);
        }
        let session_store: Arc<dyn meerkat::SessionStore> = Arc::new(meerkat::MemoryStore::new());
        let mut factory = AgentFactory::new(&runtime_root)
            .session_store(session_store.clone())
            .runtime_root(runtime_root.clone())
            .project_root(project_root.clone())
            .builtins(true)
            .shell(true)
            .with_shell_limits(shell_limits.clone())
            .mob(true)
            .comms(true)
            .memory(true)
            .mcp_apps(console_ui.mcp_apps_sandbox_url.is_some());
        // As in the persistent arm: the paths the gateway declares to the
        // members' file tools.
        factory = meerkat_meta::gateway_composition::declare_host_paths(
            factory,
            launch_state_paths(&layout),
            launch_named_paths(
                &workspace_root,
                &runtime_root,
                &paths,
                provider_credentials_root.as_deref(),
                &definition,
            ),
        );
        // As in the persistent arm: the launch's provider credential store.
        if let Some(persistence) = provider_auth_persistence.clone() {
            factory = factory.with_provider_auth_persistence(persistence);
        }
        if image_generation {
            factory = factory.with_image_generation_machine(
                meerkat_meta::mob_handle_runtime::weak_image_generation_machine(&adapter),
            );
        }
        if let Some(ref ctx) = context_root {
            factory = factory.context_root(ctx.clone());
        }
        factory = member_mcp_custody.install(factory);
        // As in the persistent arm: the owner check and the people's
        // accounts in this factory's credential store.
        if let Some(check) = &personal_accounts {
            check
                .keep_accounts_in(
                    &factory,
                    adapter.provider_auth_runtime_authority(),
                    meerkat_meta::storage_provider::default_meerkat_level_realm(),
                    None,
                )
                .map_err(personal_accounts_unavailable)?;
            factory = check.install(factory, None);
        }
        // Same producer as the persistent arm: host config first, the
        // compaction declaration on top.
        let config = gateway_agent_config(host_config.as_ref(), compaction_policy.as_ref())?;
        let member_model_config = Arc::new(config.clone());
        let mut builder = member_agent_builder(factory, config);
        let host_default_decorator = Arc::clone(&builder.default_agent_llm_client_decorator);
        builder.default_session_store = Some(Arc::new(meerkat_store::StoreAdapter::new(
            session_store.clone(),
        )));
        builder.default_blob_store = Some(blob_store.clone());
        let jobs: Arc<dyn meerkat::DetachedJobStore> =
            Arc::new(meerkat::MemoryDetachedJobStore::new());
        let runtime_delivery = meerkat_meta::mob_handle_runtime::MobRuntimeDelivery::new(
            Arc::clone(&runtime_store),
            Arc::clone(&jobs),
        );
        builder.default_detached_job_store = Some(Arc::clone(&jobs));
        builder.default_shell_job_delivery_projector =
            Some(meerkat::JobOutboxProjector::new_for_realm(
                jobs,
                runtime_delivery.inbox(),
                meerkat_meta::storage_provider::DEFAULT_MEERKAT_LEVEL_REALM_ID,
            ));
        let agent_mob_tools_slot = Arc::clone(&builder.default_mob_tools);

        // The default TUX launch is ephemeral: a memory-backed workgraph
        // keeps the feature available (tools stay profile-gated). Memory
        // store = single process, so no admission sidecar. The register's
        // store is made beside it, for the members' register tools where
        // the host turned them on.
        let workgraph_stores = meerkat_meta::workgraph_wiring::WorkGraphStores::ephemeral();
        let ephemeral_workgraph =
            workgraph_stores.service_for_host(&runtime_id, None, &host_workgraph_attention);
        // The launch's pursuit, as on the persistent launch: the tools are
        // installed over the pursuit's value of the service.
        let workgraph_pursuit = launch_workgraph_pursuit(ephemeral_workgraph);
        let ephemeral_workgraph = workgraph_pursuit.workgraph_service().clone();
        let workgraph_admission_slot =
            meerkat_meta::workgraph_wiring::install_workgraph_tools(&builder, &ephemeral_workgraph);
        let workgraph_service = Some(ephemeral_workgraph);
        let session_service = Arc::new(PersistentSessionService::new(
            builder,
            64,
            session_store,
            Arc::clone(&runtime_store),
            blob_store,
        ));
        session_service
            .acquire_canonical_runtime_adapter(Some(Arc::clone(&adapter)))
            .context("failed to acquire the process-local gateway session runtime owner")?;
        // The launch keeps its mob in memory, and says so to the mob set it
        // declares its mob to, which creates the mob there.
        let mut spec = MobBootstrapSpec::declared(
            definition,
            meerkat_meta::mob_composition_manifest::DeclaredMobStore::in_memory(),
            session_service,
        )
        .with_member_model_config(member_model_config)
        .with_member_mcp_custody(Arc::clone(&member_mcp_custody))
        .with_host_default_agent_llm_client_decorator(host_default_decorator)
        // The SAME store handed to MeerkatMachine::persistent above.
        .with_durable_runtime_store(&runtime_store)
        .with_session_runtime_adapter(adapter.clone())
        .context("failed to acquire the gateway session runtime owner")?
        .with_workgraph_service(workgraph_service.clone())
        .with_workgraph_pursuit(workgraph_pursuit)
        .with_workgraph_admission_slot(workgraph_admission_slot)
        .with_gateway_work_register(Some(workgraph_stores.register()), work_register_tools)
        .with_runtime_delivery(runtime_delivery)
        .with_agent_mob_tools(agent_mob_tools_slot)
        .context("failed to install ephemeral gateway agent mob tools")?;
        spec.runtime_adapter = Some(adapter);
        spec.binary_blob_store = Some(binary_blob_store);
        spec = spec.with_host_blob_stores(host_blob_stores);
        // The service's session and blob stores are explicitly process-local;
        // no disk-backed session store is advertised by this launch.
        let mut slots = vec![
            meerkat_meta::storage_health::StorageSlotSummary::declared_ephemeral(
                "sessions",
                "MemoryStore",
                "declared by the default ephemeral launch (persistent_sessions = false)",
            ),
            meerkat_meta::storage_health::StorageSlotSummary::declared_ephemeral(
                "runtime",
                "InMemoryRuntimeStore",
                "declared by the default ephemeral launch",
            ),
            meerkat_meta::storage_health::StorageSlotSummary::declared_ephemeral(
                "jobs",
                "MemoryDetachedJobStore",
                "declared by the default ephemeral launch",
            ),
            meerkat_meta::storage_health::blob_slot_summary(
                meerkat_meta::storage_health::BlobDurability::DeclaredEphemeral,
            ),
            meerkat_meta::storage_health::StorageSlotSummary::declared_ephemeral(
                "console",
                "InMemoryConsoleLogStore",
                "declared by the default ephemeral launch",
            ),
            meerkat_meta::storage_health::StorageSlotSummary::declared_ephemeral(
                "metadata",
                "InMemoryMetadataStore",
                "declared by the default ephemeral launch",
            ),
            meerkat_meta::storage_health::StorageSlotSummary::declared_ephemeral(
                "workgraph",
                "MemoryWorkGraphStore",
                "declared by the default ephemeral launch",
            ),
        ];
        slots.push(
            meerkat_meta::storage_health::StorageSlotSummary::declared_ephemeral(
                "jobs",
                "MemoryDetachedJobStore",
                "declared by the ephemeral launch mode",
            ),
        );
        slots.extend(meerkat_meta::storage_health::scratch_ring_buffer_slots());
        // Declared, not silent: this launch keeps mob state in memory by
        // design, and the census now says so rather than omitting the slot.
        slots.push(
            meerkat_meta::storage_health::StorageSlotSummary::declared_ephemeral(
                "mob",
                "MobStorage(in-memory)",
                "declared by the ephemeral launch mode: mob events and adopted identity \
                 declarations do not survive gateway restart",
            ),
        );
        spec.resolved_storage = Some(
            meerkat_meta::storage_health::ResolvedStorageSummary::new(
                meerkat_meta::storage_health::BlobDurability::DeclaredEphemeral,
                None,
            )
            .with_slots(slots),
        );
        // This process-local launch keeps the schedule firing host and voice
        // host disabled; their gateway configuration is persistent-only.
        (spec, None, workgraph_service, None)
    };
    let (session_spec, schedule_host_inputs, workgraph_service, voice_inputs) = session_bootstrap;
    // Every member build classifies the personal servers it carries, with
    // the owner check installed on the member factory above.
    let session_spec = match &personal_accounts {
        Some(check) => session_spec.with_personal_mcp_accounts(check.clone()),
        None => session_spec,
    };
    let mob_spec = session_spec.with_options(MobBootstrapOptions {
        allow_ephemeral_sessions: !persistent_sessions,
        notify_orchestrator_on_resume: true,
        default_llm_client: None,
    });

    let bootstrap_plan =
        meerkat_meta::gateway_composition::GatewayRuntimeBootstrapPlan::console_http(
            mob_spec,
            meerkat_meta::MetaConfig {
                modules: Vec::new(),
                discovery: meerkat_meta::DiscoverySpec {
                    namespace: format!("tux.{}", short_hash(&key)),
                    modules: Vec::new(),
                },
                pre_spawn: Vec::new(),
            },
            Duration::from_secs(30),
        );
    // A persistent launch's runtime keeps its metadata in the state
    // directory's metadata store.
    let bootstrap_plan = match &console_stores {
        Some(stores) => bootstrap_plan.with_persistent_metadata(Arc::clone(&stores.metadata)),
        None => bootstrap_plan,
    };
    // The origins of other gateways' Console pages that this gateway
    // answers, and the other gateways its own Console page reads: the
    // runtime holds both from its bootstrap on.
    let bootstrap_plan = bootstrap_plan
        .with_console_allowed_origins(console_allowed_origins)
        .with_console_listed_gateways(console_listed_gateways);
    let mut composition = meerkat_meta::gateway_composition::GatewayComposition::prepare(
        meerkat_meta::gateway_composition::GatewayCompatibilityProfile::ConsoleHttp,
        bootstrap_plan,
    )
    .bootstrap()
    .await
    .map_err(|error| refuse_bootstrap(&request_id, &error))?;
    let runtime = composition.runtime_mut();
    // And its console log in the state directory's console store, installed
    // right after the bootstrap, as rpc_gateway installs it.
    if let Some(stores) = console_stores {
        runtime.set_console_log_store(stores.console_log);
    }
    // The console log's retention, declared over the store the runtime
    // holds now.
    if let Some(retention) = console_log_retention {
        runtime
            .set_console_log_retention(retention)
            .map_err(|error| {
                refuse_init(
                    &request_id,
                    -32602,
                    format!("init params: console_log.retention_ms: {error}"),
                )
            })?;
    }

    // Load contacts.toml if present. This enables meta/cross_mob/directory
    // (lookup of known mob addresses) without requiring peer mob handles.
    // High-level wire/unwire/send still need peer handles and are gated
    // separately by has_peer_mob_handles().
    let mut control_grants = ControlGrantTable::new();
    if let Some(ref contacts_path) = paths.contacts_toml {
        let contacts_text = fs::read_to_string(contacts_path)
            .with_context(|| format!("failed to read {}", contacts_path.display()))?;
        let directory = ContactDirectory::from_toml(&contacts_text)
            .with_context(|| format!("failed to parse {}", contacts_path.display()))?;
        if let Some(configured) =
            ControlGrantTable::from_toml(&contacts_text).with_context(|| {
                format!(
                    "failed to parse control grants in {}",
                    contacts_path.display()
                )
            })?
        {
            control_grants = configured;
        }
        runtime.set_contact_directory(directory);
    }

    // Opt-in ABAC: a `config/access.toml` wires the access controller into
    // every console and SSE surface. Console admin edits persist back to
    // the same file, so the deployment's access policy survives restarts.
    if let Some(ref access_path) = paths.access_toml {
        let controller = meerkat_meta::AccessController::load(access_path)
            .map_err(|error| anyhow!("failed to load {}: {error}", access_path.display()))?;
        runtime.set_access_controller(controller);
    }
    // The Console's session fence record (revoked sessions, principals whose
    // tokens never expire) lives in the state directory, in a file of its
    // own. A declared-ephemeral state root keeps none: a revocation there is
    // refused rather than lost at the next start.
    if !layout.is_declared_ephemeral() {
        let fences = meerkat_meta::ConsoleSessionFences::open_in_state_dir(layout.state_dir())
            .map_err(|error| anyhow!("failed to open the console session fence record: {error}"))?;
        runtime.set_console_session_fences(fences);
    }
    // Without an enforced access controller the Flow Editor refuses host
    // deploys unless the launch opted in.
    if flow_editor_host_deploy {
        tracing::warn!(
            "--allow-flow-editor-host-deploy: the Flow Editor on this gateway's listener lets \
             every caller that no enforced access controller governs run rkat on this host"
        );
        runtime.allow_flow_editor_host_deploy(true);
    }
    // The console this gateway serves mounts its MCP door only where the
    // launch asked for it (`console_mcp`, else `META_CONSOLE_MCP`).
    runtime.serve_console_mcp(console_mcp);
    // A host deploy's `rkat` process could not carry this launch's provider
    // credential store, so the runtime refuses one typed.
    if provider_auth_persistence.is_some() {
        runtime.set_explicit_provider_credentials(true);
    }

    // Load (or mint and persist) the gateway's Ed25519 signing keypair.
    // Stored under the same state directory the registry lives in, which
    // already survives across runs. Cross-process peers fetch the
    // resulting pubkey via `meta/peer_pubkey`; inproc-only deployments
    // never use it but it's cheap to keep one ready.
    //
    // Whether the key is there is read before the load, which mints one when
    // it finds none: a key minted over a state directory that was already in
    // use replaces one that peers may have pinned, and the start's report
    // says so.
    let peer_key_path = gateway_home.join(meerkat_meta::GATEWAY_PEER_KEY_FILE);
    let peer_key_was_there = peer_key_path.exists();
    let peer_keys = GatewayPeerKeys::load_or_create(&gateway_home).with_context(|| {
        format!(
            "failed to load or mint gateway peer key under {}",
            gateway_home.display()
        )
    })?;
    let minted_key_over_used_state =
        (!peer_key_was_there && mob_store_was_there).then_some(peer_key_path);
    runtime.set_gateway_peer_keys(peer_keys);

    // The work order exchange declaration the launch carries is taken
    // before the gateway serves anything; one that could not be recorded
    // fails the init.
    if let Some(document) = params.work_order_exchange_toml.as_deref() {
        runtime
            .declare_work_order_exchange_toml(document)
            .await
            .map_err(|error| anyhow!("work_order_exchange_toml {error}"))?;
    }

    // Identity-first mode (downstream ask K0): give this gateway the
    // durable-identity substrate — continuity records, lease-fenced
    // embodiment, resume-first restore with the Broken-identity repair task,
    // and the tolerant identity lifecycle paths. Default providers are
    // constructed from the existing store paths; the roster is seeded from
    // init params and extended at runtime by `meta/ensure_member`.
    let _identity_roster_provider: Option<
        Arc<meerkat_meta::identity_first::MutableRosterProvider>,
    > = if identity_first {
        use meerkat_meta::identity_first::{
            AgentRuntimeServices, DurabilityPolicy, IdentityFirstRuntimeContext, IdentityRuntime,
            IdentityRuntimeConfig, MutableRosterProvider,
        };

        let store_dir = layout.state_dir();
        fs::create_dir_all(store_dir)
            .with_context(|| format!("failed to create {}", store_dir.display()))?;
        let continuity_db = layout.continuity_db().map_err(|e| anyhow!("{e}"))?.path;
        let substrate = meerkat_meta::gateway_wiring::open_identity_substrate(&continuity_db)
            .await
            .map_err(|e| anyhow!("{e}"))?;

        let mob_handle = meerkat_meta::gateway_wiring::identity_mob_handle(runtime);
        // The seams every composition gives its identity bridge: the session
        // service, the committed-boundary recoverer, the member model config
        // and the controller pin source.
        let mut bridge = meerkat_meta::gateway_wiring::identity_session_bridge(
            runtime.mob_runtime(),
            mob_handle.clone(),
        );
        if let Some((identity, first, second)) =
            meerkat_meta::identity_first::conflicting_role_migration_declaration(
                &role_migration_declarations,
            )
        {
            anyhow::bail!(
                "role_migrations declares '{identity}' twice with different predecessor roles \
                 ('{first}' and '{second}'); migration authority cannot be resolved by order"
            );
        }
        // A declared migration restamps a member's durable role, comms name
        // and binding, so the boot record must name every one the host armed.
        for declaration in &role_migration_declarations {
            tracing::info!(
                identity = %declaration.identity,
                from_role = %declaration.from_role,
                "activation declares a member role migration"
            );
        }
        bridge = bridge.with_role_migration_declarations(role_migration_declarations);
        let bridge: Arc<dyn meerkat_meta::identity_first::SessionBridge> = Arc::new(bridge);

        let irt = IdentityRuntime::new(IdentityRuntimeConfig {
            continuity_store: substrate.continuity_store,
            lease_provider: substrate.lease_provider,
            runtime_instance_id: format!("meta-gateway-{}", std::process::id()),
            has_runtime_store: persistent_sessions,
            durability_policy: DurabilityPolicy::SyncWriteThrough,
            bridge: Some(bridge),
            default_timeout: None,
        })
        .with_runtime_services(AgentRuntimeServices::new(mob_handle.clone()));
        // A member parked with a session repair hold names the exact
        // `rkat session repair-wholeblob` commands for the runtime store this
        // launch opened; the ephemeral launch has nothing to repair.
        irt.set_session_repair_scope(
            runtime
                .resolved_storage()
                .as_ref()
                .and_then(meerkat_meta::identity_first::SessionRepairScope::from_resolved_storage),
        );
        // `storage-migrate-native` leaves the first-boot manifest of a
        // migrated state directory there; the first roster compile carries
        // it out. The ephemeral launch has no state directory to migrate.
        irt.set_first_boot_state_dir(persistent_sessions.then(|| store_dir.to_path_buf()));
        // The held-completion marks a held bootstrap left in the same
        // directory refuse an ordinary wake of their members here too.
        irt.set_held_completion_state_dir(persistent_sessions.then(|| store_dir.to_path_buf()));
        // Its identity records (each build's tool record, each rotation's
        // intent, the lifecycle projection's cursor and the side effects it
        // owes) go to the runtime's metadata store, as rpc_gateway's do: the
        // state directory's on a persistent launch, so a restart keeps them.
        meerkat_meta::gateway_wiring::keep_identity_records_in_runtime_metadata(&irt, runtime);

        let roster = Arc::new(MutableRosterProvider::new(identity_roster_seed));
        let mob_definition = mob_handle.definition().clone();
        let irt = Arc::new(irt);
        // Register continuity owners before a stopped mob resumes, then apply
        // the roster. The installer owns cleanup if either stage fails.
        runtime.set_console_identity_roster(roster.clone());
        let context = Arc::new(IdentityFirstRuntimeContext::new(
            irt,
            roster.clone(),
            None,
            None,
            Some(mob_definition),
        ));
        runtime
            .install_and_bootstrap_identity_first_context(context, &roster.snapshot())
            .await
            .context("identity-first bootstrap failed")?;
        // The launch says how the identity planes of the mobs it hosts
        // beside its launch mob are composed. Its roster is its launch
        // mob's own (the agents the console manages there): another mob
        // gets its identity plane with no agent of it.
        meerkat_meta::gateway_wiring::HostMobIdentities::new(roster.clone(), persistent_sessions)
            .with_session_repair_scope(
                runtime.resolved_storage().as_ref().and_then(
                    meerkat_meta::identity_first::SessionRepairScope::from_resolved_storage,
                ),
            )
            .with_roster_of_the_launch_mob_alone(mob_handle.mob_id().clone())
            .hand_over_to(runtime);
        tracing::info!(
            roster = roster.snapshot().len(),
            continuity_db = %continuity_db.display(),
            "identity-first gateway mode active"
        );
        Some(roster)
    } else {
        runtime
            .activate_without_identity_context()
            .await
            .context("failed to activate classic local runtime")?;
        None
    };

    if !used_workspace_config {
        let mut labels = BTreeMap::new();
        labels.insert("surface".to_string(), "tux".to_string());
        labels.insert("ui".to_string(), "meerkat-tux".to_string());
        if let Some(realm) = realm {
            labels.insert("realm".to_string(), realm.to_string());
        }
        runtime
            .mob_handle()
            .ensure_member(
                SpawnMemberSpec::new(ProfileName::from("alpha"), AgentIdentity::from("alpha"))
                    .with_labels(labels),
            )
            .await
            .map_err(|error| anyhow!("failed to spawn fallback alpha meerkat: {error}"))?;
    }

    // Mob announcements attach once the identity runtime is installed and
    // before the control listener seals its keyed inject plane: the order
    // every surface composes them in.
    if let Some(announcements) = announcements {
        announcements
            .compose(runtime, &layout)
            .map_err(|error| anyhow!("mob_announcements: {error}"))?;
    }

    // Bind the cross-mob control listener after identity-first attachment so
    // its startup log reflects the final authority posture (the handler
    // re-reads the identity slot per request either way).
    if let Some(addr) = control_listen.as_ref() {
        let authorizer = Arc::new(ControlAuthorizer::with_grants_for_audience(
            control_grants,
            runtime.mob_id(),
        ));
        let advertised = runtime
            .start_control_listener_with_authorizer(addr, authorizer)
            .await
            .map_err(|error| anyhow!("--control-listen {addr}: {error}"))?;
        tracing::info!(%advertised, "cross-mob control listener bound");
        // The runtime is composed: seal what the listener's keyed inject
        // plane serves, through the composition every surface shares.
        meerkat_meta::mob_announcements::compose_keyed_inject_plane(
            runtime,
            meerkat_meta::mob_announcements::KeyedInjectPlane::default(),
        )
        .map_err(|error| anyhow!("--control-listen {addr}: {error}"))?;
    }

    // Start schedule delivery only after identity-first attachment. The host
    // owns a snapshot of the authority Arc, so starting it before this point
    // would permanently reject every generated `rt:*` target.
    let (schedule_host, _schedule_watchdog) = if let Some((
        schedule_service,
        mob_target_registry,
        service,
        schedule_store_path,
        schedule_firing_host_binding,
        adapter,
    )) = schedule_host_inputs
    {
        let mob_state = meerkat_meta::gateway_composition::adopt_schedule_mob_targets(
            runtime,
            &schedule_service,
            &mob_target_registry,
        )
        .await;
        // Shared with rpc_gateway: the watchdog liveness contract log, the
        // host spawn, the firing-intent gate bind and the boot probe were
        // byte-identical in both binaries, every log string included. This
        // gateway declares no host runnables (it has no memory steward and no
        // SDK callback plane), which is now an explicit `None` FIELD rather
        // than a hard-coded argument nobody could see was a divergence.
        let (schedule_host, watchdog) =
            meerkat_meta::gateway_composition::spawn_gateway_schedule_host(
                runtime,
                mob_state,
                meerkat_meta::gateway_composition::GatewayScheduleHostInputs {
                    schedule_service,
                    session_service: service,
                    runtime_adapter: adapter,
                    schedule_store_path,
                    firing_host_binding: schedule_firing_host_binding,
                    runnable_host: None,
                    workgraph_service: workgraph_service.clone(),
                    owner_id: runtime_id.clone(),
                },
            )
            .await;
        (schedule_host, Some(watchdog))
    } else {
        (None, None)
    };

    let composition = composition.activate();
    let runtime = composition.runtime();
    runtime
        .set_gating_escalation_routes(escalation_routes)
        .await;
    // The HTTP listener was bound at init, right behind the exposure gate and
    // the resume lookup (`http_binding` above); only serving it waited.

    let control_listen_address = runtime.control_listener_advertised_address();
    registry.entries.retain(|entry| entry.key != resume_key);
    registry.entries.push(RuntimeRegistryEntry {
        key: resume_key.clone(),
        runtime_id: runtime_id.clone(),
        http_base_url: http_base_url.clone(),
        pid: std::process::id(),
        updated_at_ms: current_time_ms(),
        control_listen_address: control_listen_address.clone(),
        http_public_base_url: http_public_base_url.clone(),
    });
    save_registry(&registry_file, &registry)?;

    let mut decisions = runtime_decision_state(console_ui, console_read_only);
    if let Some(auth) = params.auth_config.as_ref() {
        let configured = meerkat_meta::console_auth_config::parse_console_auth_config(auth)
            .map_err(|error| anyhow!("{error}"))?;
        decisions.auth = configured.auth;
        decisions.trusted_oidc = configured.trusted_oidc;
        decisions.console.require_app_auth = true;
    }
    #[cfg(feature = "openai-live")]
    let controller = if let Some(registration) = params.console_voice.as_ref() {
        let (service, machine, factory, config, _) =
            voice_inputs.ok_or_else(|| anyhow!("console_voice requires persistent sessions"))?;
        meerkat_meta::console_voice::ConsoleVoiceController::with_live_host(
            runtime,
            service,
            machine,
            factory,
            config,
            meerkat_meta::public_live_config::PublicLiveRegistration::parse_console(registration)
                .map_err(|error| anyhow!("console_voice: {error}"))?,
        )
        .map_err(|error| anyhow!("console voice composition failed: {error}"))?
    } else {
        meerkat_meta::console_voice::ConsoleVoiceController::default()
    };
    #[cfg(not(feature = "openai-live"))]
    let controller = {
        let _ = voice_inputs;
        meerkat_meta::console_voice::ConsoleVoiceController::default()
    };
    meerkat_meta::gateway_composition::warn_on_non_loopback_bind(
        meerkat_meta::gateway_composition::GatewaySurface::MetaGateway,
        http_binding.local_addr(),
        &decisions,
    );
    let app = console_reference_app(runtime, decisions, console_nested_mobs)
        .layer(axum::Extension(controller.clone()));
    // Before anything is served: console sends a previous process accepted
    // and did not see settle are settled from the runtime's evidence.
    runtime.reconcile_interrupted_console_sends().await;
    // The trust this start is missing: a signing key minted over a state
    // directory in use, a file of paired runtime hosts that did not load,
    // recorded links to other gateways this build cannot read. The
    // observations, the warnings and the members are the stdio gateway's,
    // by the same call. A report only: it refuses nothing and repairs
    // nothing, and a start that misses nothing answers what it always did.
    let missing_trust = runtime
        .report_start_missing_trust(minted_key_over_used_state.as_deref())
        .await;
    // Listen for SIGINT and SIGTERM before the init response announces the
    // gateway: a stop signal from then on, also one that lands before the run
    // loop below first waits, runs the graceful shutdown. Registered by that
    // first wait instead, a signal in between found no handler installed and
    // its default action ended the process with the executor lease held.
    let shutdown = meerkat_meta::shutdown_signal::shutdown_signal();
    let mut init_answer = init_response(
        request_id,
        &runtime_id,
        &http_base_url,
        "created",
        control_listen_address.as_deref(),
        http_public_base_url.as_deref(),
    );
    if let Some(result) = init_answer.get_mut("result").and_then(Value::as_object_mut) {
        result.extend(missing_trust);
    }
    print_json_line(&init_answer);
    let mut http_server = http_binding.serve(app);

    // `meta_gateway` serves the console/admin API over HTTP. It is NOT the
    // SDK's stdin JSON-RPC gateway — that is the separate `rpc_gateway` binary.
    // The SDK's PersistentTransport drives a gateway by sending JSON-RPC lines
    // (init, then reconcile_identity, send, ...) over stdin; we already consumed
    // the single init line above. If more JSON-RPC arrives on stdin, this binary
    // was misconfigured as the SDK gateway (a common mix-up, since the SDK env
    // var is named META_RPC_GATEWAY_BIN and the release ships this binary).
    // Answer each such line with a clear JSON-RPC error instead of silently
    // ignoring it, so the SDK surfaces an actionable failure immediately rather
    // than blocking forever waiting for a response that never comes.
    let stdin_guard = async move {
        let mut line = String::new();
        loop {
            line.clear();
            match reader.read_line(&mut line).await {
                Ok(0) => {
                    // Unlike rpc_gateway, this binary outlives its stdin by
                    // design (see below); say so, or a later exit gets
                    // misattributed to the EOF.
                    tracing::info!(
                        "stdin closed by the launching process; meta_gateway keeps serving HTTP \
                         until SIGINT or SIGTERM"
                    );
                    break;
                }
                Err(error) => {
                    tracing::warn!(
                        %error,
                        "stdin read failed; meta_gateway keeps serving HTTP until SIGINT or SIGTERM"
                    );
                    break;
                }
                Ok(_) => {}
            }
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let id = serde_json::from_str::<Value>(trimmed)
                .ok()
                .and_then(|value| value.get("id").cloned())
                .unwrap_or(Value::Null);
            print_json_line(&serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {
                    "code": -32601,
                    "message": "meta_gateway serves the console/admin API over HTTP and does not handle SDK stdin JSON-RPC after init. Point your SDK gateway path (META_RPC_GATEWAY_BIN) at the 'rpc_gateway' binary instead."
                }
            }));
        }
        // stdin ended: keep serving HTTP until ctrl-c rather than tearing down
        // the console out from under any live HTTP clients.
        std::future::pending::<()>().await;
    };

    let run_end = tokio::select! {
        // SIGINT *and* SIGTERM: a container stop sends SIGTERM, and waiting
        // on ctrl_c alone meant the graceful path never ran on an ordinary
        // deploy. See `meerkat_meta::shutdown_signal` for why that became
        // load-bearing at 0.8.22 (unreleased schedule executor lease).
        outcome = http_server.wait() => RunEnd::HttpServer(outcome),
        () = stdin_guard => RunEnd::StdinGuard,
        signal = shutdown => RunEnd::Signal(signal),
    };
    // Name the branch that ended run() BEFORE the shutdown sequence, so a
    // wedge in it still leaves the reason in the log. `reason=` is one of
    // `RunEnd`'s tokens; `signal=` is present only when the reason is
    // `signal`.
    let exit_reason = run_end.reason();
    let exit_signal = run_end.signal();
    tracing::info!(
        reason = %exit_reason,
        signal = exit_signal.map(tracing::field::display),
        "meta_gateway run loop ended; running graceful shutdown"
    );
    if let RunEnd::HttpServer(outcome) = run_end {
        let failure = match outcome {
            meerkat_meta::gateway_composition::GatewayHttpDrainOutcome::Completed(Ok(())) => None,
            meerkat_meta::gateway_composition::GatewayHttpDrainOutcome::Completed(Err(error)) => {
                Some(anyhow::Error::new(error).context("gateway HTTP server failed"))
            }
            meerkat_meta::gateway_composition::GatewayHttpDrainOutcome::TimedOut => {
                Some(anyhow!("gateway HTTP server wait timed out"))
            }
            meerkat_meta::gateway_composition::GatewayHttpDrainOutcome::JoinFailed(error) => {
                Some(anyhow!("gateway HTTP server task failed: {error}"))
            }
        };
        if let Some(error) = failure {
            // main() reports this as a JSON-RPC error on stdout and exits 1;
            // the log stream is stderr, so name it there too.
            tracing::error!(
                error = %format!("{error:#}"),
                "meta_gateway exiting without graceful shutdown: the HTTP server task ended \
                 abnormally"
            );
            return Err(error);
        }
    }

    // Release the schedule executor lease on the graceful path.
    //
    // `ScheduleHostHandle::shutdown` is what calls
    // `driver.release_executor_lease()`. Dropping the handle only SIGNALS the
    // supervisor; tokio gives no guarantee that the woken supervisor is polled
    // between main's completion and runtime teardown, so the release may never
    // run. Both gateways previously bound `_schedule_host` and relied on Drop,
    // which left the lease row held: measured on a production store as all four
    // of owner_id / lease_token / acquired_at_ms / expires_at_ms still set 57s
    // past a CLEAN exit.
    //
    // Cost of leaving it held, from `shutdown_signal`: the replacement process
    // gets `AcquireScheduleExecutorLeaseOutcome::Busy`, its tick returns without
    // calling `claim_due_occurrences`, and SCHEDULES DO NOT FIRE for up to
    // `lease_duration` (60s) after every restart. The claim watchdog cannot see
    // it - its overdue threshold is longer than the window.
    //
    // This runs BEFORE `composition.shutdown()` because releasing the lease is a
    // store write, and the composition teardown is what closes the store.
    if let Some(schedule_host) = schedule_host {
        schedule_host.shutdown().await;
    }

    let shutdown = composition
        .shutdown(
            http_server,
            || async {
                if let Err(error) = controller.shutdown().await {
                    tracing::warn!(%error, "console voice shutdown did not attest complete cleanup");
                }
            },
            || async {
                // Only this gateway's own entry: another gateway started
                // under the same resume key (and so with the same runtime
                // id) keeps the entry it wrote.
                let own_pid = std::process::id();
                let mut registry = load_registry(&registry_file);
                registry
                    .entries
                    .retain(|entry| entry.key != resume_key || entry.pid != own_pid);
                save_registry(&registry_file, &registry)
            },
        )
        .await;
    if let Err(error) = shutdown.cleanup {
        tracing::error!(
            reason = %exit_reason,
            error = %error,
            "meta_gateway shutdown finished with a registry cleanup failure; exiting"
        );
        return Err(error);
    }
    // The closing bookend to the "run loop ended" line: if this one is
    // missing from a log that has the first, the shutdown sequence wedged.
    // It says "complete" only when the runtime's report attests its cleanup;
    // otherwise it says what the report does not attest. The exit status is
    // the same in every case.
    match shutdown.runtime.closing() {
        meerkat_meta::gateway_composition::GatewayRuntimeClosing::CleanupCompleted => {
            tracing::info!(
                reason = %exit_reason,
                signal = exit_signal.map(tracing::field::display),
                "meta_gateway shutdown complete; exiting"
            );
        }
        meerkat_meta::gateway_composition::GatewayRuntimeClosing::CleanupRetainedUntilProcessExit => {
            tracing::info!(
                reason = %exit_reason,
                signal = exit_signal.map(tracing::field::display),
                "meta_gateway shutdown ran to its end; its durable child mobs are held until \
                 this process exits; exiting"
            );
        }
        meerkat_meta::gateway_composition::GatewayRuntimeClosing::CleanupNotCompleted {
            not_completed,
        } => {
            tracing::warn!(
                reason = %exit_reason,
                signal = exit_signal.map(tracing::field::display),
                runtime_shutdown_report = "present",
                not_completed = %not_completed.join(","),
                "meta_gateway shutdown ran to its end, but the runtime's cleanup did not \
                 complete; exiting"
            );
        }
        meerkat_meta::gateway_composition::GatewayRuntimeClosing::ReportAbsent => {
            tracing::warn!(
                reason = %exit_reason,
                signal = exit_signal.map(tracing::field::display),
                runtime_shutdown_report = "absent",
                "meta_gateway shutdown ran to its end, but the runtime gave no report of its \
                 own shutdown, so its cleanup is not attested; exiting"
            );
        }
        // The enum may grow: an outcome this binary does not know attests
        // nothing either.
        _ => {
            tracing::warn!(
                reason = %exit_reason,
                signal = exit_signal.map(tracing::field::display),
                "meta_gateway shutdown ran to its end, but the runtime's cleanup is not \
                 attested; exiting"
            );
        }
    }
    if exit_signal.is_some() {
        // Tokio's stdin adapter performs a blocking read that cannot be
        // cancelled by dropping its future; on the signal path stdin may still
        // be open (a terminal, or a parent holding the pipe), so the runtime
        // destructor would wait forever for that helper thread and the process
        // would log "exiting" and then never exit. The shutdown sequence above
        // has run to its end, and the closing line says what it attests; exit
        // explicitly, as rpc_gateway does.
        std::process::exit(0);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The launch option `identity_roster` refuses a row that names tool
    /// overrides, as the roster callback does and in its words: the row
    /// type has no member for them and would drop it without a word, so
    /// the agent would be built on its whole profile. Rows that name none,
    /// and a null member, are read as before.
    #[test]
    fn the_launch_roster_refuses_a_row_that_names_tool_overrides() -> anyhow::Result<()> {
        let init = |rows: Value| {
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "meta/init",
                "params": {"identity_roster": rows},
            })
            .to_string()
        };
        let row = |identity: &str| json!({"identity": identity, "profile": "worker"});
        let mut overridden = row("desk:two");
        overridden["tool_overrides"] = json!({"families": {"memory": "disable"}});
        let refused = match parse_init_line(&init(json!([row("desk:one"), overridden]))) {
            Err(refused) => format!("{refused:#}"),
            Ok(_) => String::from("the launch read the rows"),
        };
        assert!(
            refused.contains("identity_roster")
                && refused.contains("roster row 'desk:two' names `tool_overrides`"),
            "{refused}"
        );
        let mut reset = row("desk:two");
        reset["tool_overrides"] = json!({});
        assert!(parse_init_line(&init(json!([reset]))).is_err());

        let mut null_member = row("desk:two");
        null_member["tool_overrides"] = Value::Null;
        let (_id, params) = parse_init_line(&init(json!([row("desk:one"), null_member])))?;
        let read = params.identity_roster.unwrap_or_default();
        let identities: Vec<&str> = read.iter().map(|spec| spec.identity.as_str()).collect();
        assert_eq!(identities, ["desk:one", "desk:two"]);
        Ok(())
    }

    /// Both arms build their members through [`member_agent_builder`], which
    /// prepares each member's construction only after its configured MCP
    /// servers have connected or failed.
    #[test]
    fn both_arms_build_members_after_their_mcp_servers_settle() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let builder = member_agent_builder(AgentFactory::new(dir.path()), Config::default());
        assert!(
            builder.wait_for_mcp,
            "a member construction waits for its configured MCP servers"
        );
        Ok(())
    }

    #[test]
    fn gating_toml_escalation_routes_load_strictly() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("gating.toml");
        std::fs::write(
            &path,
            "[actions]\npublish = \"r3\"\n\n[escalation]\ndefault = \"role:on-call\"\n\n[escalation.routes]\n\"person:alice\" = \"role:release-manager\"\n",
        )?;
        let routes = load_gating_escalation_routes(&path)?;
        assert_eq!(routes.default.as_deref(), Some("role:on-call"));
        assert_eq!(
            routes.successor_for(Some("person:alice")),
            Some("role:release-manager")
        );
        std::fs::write(&path, "[actions]\npublish = \"r3\"\n")?;
        assert_eq!(
            load_gating_escalation_routes(&path)?,
            meerkat_meta::GatingEscalationRoutes::default()
        );
        std::fs::write(&path, "[escalation]\ndefualt = \"role:on-call\"\n")?;
        assert!(load_gating_escalation_routes(&path).is_err());
        std::fs::write(&path, "[escalation]\ndefault = \" role:on-call\"\n")?;
        assert!(load_gating_escalation_routes(&path).is_err());
        // A directory that conventional discovery reports at gating.toml is
        // refused too, never read as "no gating".
        assert!(load_gating_escalation_routes(dir.path()).is_err());
        Ok(())
    }

    /// `config/mcp_accounts.toml` loads strictly, and a personal server that
    /// cannot use personal accounts among the profiles' MCP servers refuses
    /// startup.
    #[test]
    fn mcp_accounts_toml_loads_strictly_against_the_profiles() -> anyhow::Result<()> {
        let workspace = tempfile::tempdir()?;
        let config = workspace.path().join("config");
        std::fs::create_dir(&config)?;
        let definition = MobDefinition::from_toml(
            r#"
[mob]
id = "team"

[profiles.assistant]
model = "gpt-5.5"

[[profiles.assistant.tools.mcp_servers]]
name = "files"
command = "files-server"
"#,
        )?;
        let load = || load_personal_accounts(&conventional_paths(workspace.path()), &definition);
        assert!(load()?.is_none(), "no file: every server is system");

        std::fs::write(
            config.join("mcp_accounts.toml"),
            "[servers.notes]\naccounts = \"personal\"\n",
        )?;
        let Some(check) = load()? else {
            anyhow::bail!("a personal server must compose personal accounts");
        };
        assert!(check.accounts().config().is_personal("notes"));

        std::fs::write(
            config.join("mcp_accounts.toml"),
            "[servers.notes]\naccounts = \"system\"\n",
        )?;
        assert!(load()?.is_none(), "no personal server: nothing to compose");

        std::fs::write(
            config.join("mcp_accounts.toml"),
            "[servers.files]\naccounts = \"personal\"\n",
        )?;
        let refused = match load() {
            Ok(_) => anyhow::bail!("a stdio personal server must refuse startup"),
            Err(error) => error.to_string(),
        };
        assert!(
            refused.contains("personal_accounts_unsupported"),
            "{refused}"
        );

        std::fs::write(
            config.join("mcp_accounts.toml"),
            "[servers.notes]\naccounts = \"team\"\n",
        )?;
        assert!(load().is_err(), "an unknown mode refuses startup");
        Ok(())
    }

    /// The default tracing filter (RUST_LOG unset) must surface this crate's
    /// own INFO lines — storage-verb/migration progress was invisible at the
    /// old blanket "warn" default — while keeping dependencies at WARN.
    #[test]
    fn default_tracing_filter_surfaces_own_info_keeps_deps_at_warn() -> anyhow::Result<()> {
        use tracing_subscriber::layer::SubscriberExt;
        let filter = tracing_subscriber::EnvFilter::try_new(
            meerkat_meta::gateway_composition::default_tracing_filter(GATEWAY_TRACING_TARGET),
        )?;
        let subscriber = tracing_subscriber::registry().with(filter);
        // A second registered Dispatch keeps callsite interest from being
        // cached `never` by threads without a subscriber.
        let _anchor = tracing::Dispatch::new(tracing_subscriber::Registry::default());
        tracing::subscriber::with_default(subscriber, || {
            assert!(
                tracing::enabled!(
                    target: "meerkat_meta::identity_first::local_store",
                    tracing::Level::INFO
                ),
                "the crate's own INFO lines (conversion progress) must pass the default filter"
            );
            assert!(
                tracing::enabled!(target: "meta_gateway", tracing::Level::INFO),
                "the gateway binary's own INFO lines must pass the default filter"
            );
            assert!(
                !tracing::enabled!(target: "meerkat_runtime::ops_lifecycle", tracing::Level::INFO),
                "dependency INFO noise must stay filtered"
            );
            assert!(
                tracing::enabled!(target: "meerkat_runtime::ops_lifecycle", tracing::Level::WARN),
                "dependency warnings must still pass"
            );
        });
        Ok(())
    }

    #[test]
    fn console_voice_init_requires_persistent_authenticated_host()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut params = json!({
            "persistent_sessions":true,
            "auth_config":{"provider":"jwt","shared_secret":"test-console-signing-key",
                "email_allowlist":["voice@example.com"]},
            "console_voice":{
                "principal":"voice@example.com","realm":"voice",
                "auth_binding":{"realm":"voice","binding":"openai"},"voice":"marin"
            }
        });
        let parse = |params: &Value| {
            parse_init_request(
                &json!({
                    "jsonrpc":"2.0","id":1,"method":"meta/init","params":params
                })
                .to_string(),
            )
        };
        assert_eq!(parse(&params).is_ok(), cfg!(feature = "openai-live"));
        params["console_voice"]["webrtc_camera"] = json!(true);
        assert_eq!(parse(&params).is_ok(), cfg!(feature = "openai-live"));
        params["persistent_sessions"] = json!(false);
        assert!(parse(&params).is_err());
        params["persistent_sessions"] = json!(true);
        params
            .as_object_mut()
            .ok_or("params must be an object")?
            .remove("auth_config");
        assert!(parse(&params).is_err());
        Ok(())
    }

    /// `work_order_exchange_toml` carries the host's work order exchange
    /// declaration, read by the check `rpc_gateway` reads its runtime
    /// option with: a document that is no declaration, and a declaration
    /// that holds a row of another gateway, refuse the init.
    #[test]
    fn init_reads_a_work_order_exchange_declaration_and_refuses_what_is_none() {
        let init = |document: &str| {
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "meta/init",
                "params": { "work_order_exchange_toml": document }
            })
            .to_string()
        };
        let read = parse_init_request(&init("[work_order_exchange]\nrevision = 2\n"))
            .map(|(_, parsed)| parsed.work_order_exchange_toml)
            .map_err(|error| error.to_string());
        assert_eq!(
            read,
            Ok(Some("[work_order_exchange]\nrevision = 2\n".to_string()))
        );
        for document in [
            "[mobs]\nremote = \"inproc\"\n",
            "[work_order_exchange]\nrevision = 0\n",
        ] {
            let error = parse_init_request(&init(document))
                .err()
                .map(|error| error.to_string())
                .unwrap_or_default();
            assert!(
                error.contains("work_order_exchange_toml is invalid"),
                "{document:?}: {error}"
            );
        }

        // A row whose other mob is another gateway's is not served: the
        // init is refused, in the words rpc_gateway's runtime option is
        // refused with.
        let across_gateways = "[work_order_exchange]\nrevision = 1\n\n\
            [[work_order_exchange.pair]]\nid = \"desk-to-finance\"\n\
            offerer_mob = \"desk\"\nofferer_members = [\"liaison\"]\n\
            acceptor_mob = \"finance\"\nacceptor_member = \"clerk\"\n\
            to_gateway = \"finance-gateway\"\n";
        let error = parse_init_request(&init(across_gateways))
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(
            error.contains("work_order_exchange_toml is refused: route_not_served")
                && error.contains("desk-to-finance"),
            "{error}"
        );
    }

    /// The other binary implements `application_tool_policies`; this one must
    /// not pretend to. `InitParams` has no `deny_unknown_fields`, so before
    /// this refusal the key was dropped in silence.
    /// `runtime_options` is an rpc_gateway protocol that this binary never
    /// parsed. #376 routed `declare_spec_update` through it, which turned the
    /// silent drop from "an option did nothing" into "a declaration the operator
    /// relied on did nothing". Refuse the object, naming the binary that reads it.
    #[test]
    fn init_refuses_runtime_options_rather_than_dropping_them() {
        let line = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/init",
            "params": {
                "runtime_options": { "declare_spec_update": { "expected_revision": 1 } }
            }
        })
        .to_string();
        let error = parse_init_request(&line)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(
            !error.is_empty(),
            "a supplied runtime_options object must not be silently dropped"
        );
        assert!(
            error.contains("rpc_gateway") && error.contains("declare_spec_update"),
            "the refusal must name where the options work and the option that matters: {error}"
        );
    }

    /// A refused init answers on its id, with the refusal's typed data when it
    /// has one; a line that is not JSON names no id to answer on.
    #[test]
    fn a_refused_init_answers_on_its_id_with_its_typed_data() {
        let refused = |params: Value| {
            parse_init_request(
                &serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 7,
                    "method": "meta/init",
                    "params": params
                })
                .to_string(),
            )
            .err()
        };
        let lifetime = refused(serde_json::json!({ "tool_grants": { "max_lifetime_ms": 0 } }));
        assert_eq!(
            lifetime.as_ref().map(|refusal| refusal.request_id.clone()),
            Some(serde_json::json!(7))
        );
        assert_eq!(
            lifetime.and_then(|refusal| refusal.data()),
            Some(serde_json::json!({ "kind": "tool_grant_lifetime_invalid" }))
        );
        let options = refused(serde_json::json!({ "runtime_options": {} }));
        assert_eq!(
            options.as_ref().map(|refusal| refusal.request_id.clone()),
            Some(serde_json::json!(7))
        );
        assert_eq!(options.and_then(|refusal| refusal.data()), None);
        assert_eq!(
            parse_init_request("not json")
                .err()
                .map(|refusal| refusal.request_id),
            Some(Value::Null)
        );
    }

    /// An init line in which an object uses a key that begins with
    /// `$serde_json::private::` is refused before it is parsed, under its own
    /// id when that can be read, with the namespace named and nothing of the
    /// line.
    #[test]
    #[allow(clippy::panic)]
    fn init_refuses_a_line_with_a_reserved_key_before_it_is_parsed() {
        let object = r#"{"item":"private-notes","$serde_json::private::RawValue":"{}"}"#;
        for (line, id) in [
            (
                format!(
                    r#"{{"jsonrpc":"2.0","id":7,"method":"meta/init","params":{{"metadata":{object}}}}}"#
                ),
                serde_json::json!(7),
            ),
            (
                format!(
                    r#"{{"jsonrpc":"2.0","id":"init-1","method":"meta/init","params":{object}}}"#
                ),
                serde_json::json!("init-1"),
            ),
            (
                format!(r#"{{"jsonrpc":"2.0","id":{object},"method":"meta/init"}}"#),
                Value::Null,
            ),
        ] {
            let Some(refusal) = parse_init_request(&line).err() else {
                panic!("{line}: the init line is refused");
            };
            assert_eq!(refusal.request_id, id, "{line}");
            let said = refusal.to_string();
            assert!(
                said.contains("a key that begins with `$serde_json::private::`"),
                "{line}: {said}"
            );
            assert!(
                !said.contains("private-notes") && !said.contains("RawValue"),
                "{line}: {said}"
            );
        }
    }

    #[test]
    fn init_refuses_application_tool_policies_rather_than_dropping_them() {
        let line = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/init",
            "params": {
                "application_tool_policies": ["{}"]
            }
        })
        .to_string();

        let error = parse_init_request(&line)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(
            !error.is_empty(),
            "a supplied application tool policy must not be silently dropped"
        );
        // The refusal has to name the binary that DOES implement it, or the
        // host is told "no" with nowhere to go.
        assert!(
            error.contains("rpc_gateway"),
            "the refusal must name where the parameter works: {error}"
        );
    }

    #[test]
    fn init_refuses_a_prepared_application_rather_than_dropping_it() {
        // A valid carrier, an invalid one, and an explicit null are all a
        // supplied prepared application; none is read as absence.
        for carrier in [
            serde_json::json!({ "bundle_base64": "YQ==", "digest": "sha256:a" }),
            serde_json::json!("not-a-carrier"),
            serde_json::Value::Null,
        ] {
            let line = serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "meta/init",
                "params": { "prepared_application": carrier }
            })
            .to_string();

            let error = parse_init_request(&line)
                .err()
                .map(|error| error.to_string())
                .unwrap_or_default();
            assert!(
                error.contains("prepared_application")
                    && error.contains("run_persistent_with_host"),
                "a supplied prepared application ({carrier}) must be refused, naming the \
                 host-composed entry: {error}"
            );
        }
        // Genuine absence still boots this binary's ordinary path.
        let absent = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/init",
            "params": {}
        })
        .to_string();
        assert!(parse_init_request(&absent).is_ok());
    }

    /// The negative half: absence is still absence. A refusal that fired on
    /// every boot would be indistinguishable from one that works.
    #[test]
    fn an_absent_application_tool_policies_key_still_boots() -> anyhow::Result<()> {
        let line = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/init",
            "params": { "console_read_only": true }
        })
        .to_string();
        let (_id, params) = parse_init_request(&line)?;
        assert!(params.application_tool_policies.is_none());
        Ok(())
    }

    #[test]
    fn init_params_parse_http_listen_allow_remote_and_public_base_url() -> anyhow::Result<()> {
        let line = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/init",
            "params": {
                "http_listen": "0.0.0.0:8080",
                "allow_remote": true,
                "http_public_base_url": "https://mob.example.com"
            }
        })
        .to_string();

        let (_id, params) = parse_init_request(&line)?;

        assert_eq!(params.http_listen.as_deref(), Some("0.0.0.0:8080"));
        assert_eq!(params.allow_remote, Some(true));
        assert_eq!(
            params.http_public_base_url.as_deref(),
            Some("https://mob.example.com")
        );
        Ok(())
    }

    /// Precedence: init param, then `--http-listen`, then the environment,
    /// then loopback on an ephemeral port; an empty environment value is
    /// unset, a malformed one is a typed refusal naming the variable.
    #[test]
    fn resolve_http_listen_prefers_init_param_then_flag_then_env() -> Result<(), String> {
        let parse = |value: &str| -> Result<SocketAddr, String> {
            value
                .parse::<SocketAddr>()
                .map_err(|error| error.to_string())
        };
        let flag = parse("192.0.2.10:8080")?;
        assert_eq!(
            resolve_http_listen(Some("0.0.0.0:9090"), Some(flag), Some("[::]:7070"))?,
            parse("0.0.0.0:9090")?
        );
        assert_eq!(
            resolve_http_listen(None, Some(flag), Some("[::]:7070"))?,
            flag
        );
        assert_eq!(
            resolve_http_listen(None, None, Some("[::]:7070"))?,
            parse("[::]:7070")?
        );
        assert_eq!(
            resolve_http_listen(None, None, Some("  "))?,
            meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN
        );
        assert_eq!(
            resolve_http_listen(None, None, None)?,
            meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN
        );
        let error = resolve_http_listen(None, None, Some("localhost:1"))
            .err()
            .unwrap_or_default();
        assert!(error.contains("META_HTTP_LISTEN_ADDR"), "{error}");
        let error = resolve_http_listen(Some("nope"), None, None)
            .err()
            .unwrap_or_default();
        assert!(error.contains("HOST:PORT"), "{error}");
        Ok(())
    }

    /// This binary serves an OPEN console (no auth ingress), so enforced
    /// console auth can never open the exposure gate here: a non-loopback
    /// bind always needs `allow_remote`, and loopback never does.
    #[test]
    fn non_loopback_http_listen_always_needs_allow_remote_on_the_open_console()
    -> Result<(), std::net::AddrParseError> {
        use meerkat_meta::gateway_composition::{
            GatewaySurface, HttpBindPolicy, validate_http_bind_policy,
        };

        let state = runtime_decision_state(ConsoleUiConfig::default(), false);
        let remote: SocketAddr = "0.0.0.0:8080".parse()?;
        let refused = validate_http_bind_policy(
            GatewaySurface::MetaGateway,
            remote,
            HttpBindPolicy::for_gateway(false, &state),
        );
        let message = refused
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();
        assert!(message.contains("meta_gateway"), "{message}");
        assert!(message.contains("META_HTTP_ALLOW_REMOTE"), "{message}");
        assert_eq!(
            validate_http_bind_policy(
                GatewaySurface::MetaGateway,
                remote,
                HttpBindPolicy::for_gateway(true, &state),
            ),
            Ok(())
        );
        assert_eq!(
            validate_http_bind_policy(
                GatewaySurface::MetaGateway,
                "127.0.0.1:0".parse()?,
                HttpBindPolicy::for_gateway(false, &state),
            ),
            Ok(())
        );
        Ok(())
    }

    /// The init reply carries the advertised base beside the same-host one,
    /// and `null` when none was declared, so an SDK can tell "not declared"
    /// from "declared".
    #[test]
    fn init_response_reports_the_advertised_public_base_url() {
        let with = init_response(
            serde_json::json!(1),
            "rt",
            "http://127.0.0.1:41",
            "created",
            None,
            Some("https://mob.example.com"),
        );
        assert_eq!(
            with["result"]["http_public_base_url"],
            serde_json::json!("https://mob.example.com")
        );
        assert_eq!(
            with["result"]["http_base_url"],
            serde_json::json!("http://127.0.0.1:41")
        );
        let without = init_response(
            serde_json::json!(1),
            "rt",
            "http://127.0.0.1:41",
            "resumed",
            None,
            None,
        );
        assert!(without["result"]["http_public_base_url"].is_null());
    }

    #[cfg(unix)]
    #[test]
    fn config_fingerprint_keeps_absent_store_identity_after_creation() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let workspace = temp.path().join("workspace");
        fs::create_dir(&workspace)?;
        let alias = temp.path().join("workspace-alias");
        std::os::unix::fs::symlink(&workspace, &alias)?;
        let workspace = workspace.canonicalize()?;
        let supplied = alias.join("future/nested/store");
        let paths = conventional_paths(&workspace);
        let fingerprint = |store: &Path| {
            config_fingerprint(
                &workspace,
                None,
                false,
                "tux-auto",
                true,
                false,
                &workspace,
                store,
                &workspace,
                Some(&workspace),
                None,
                None,
                meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN,
                None,
                &paths,
            )
        };
        let before = meerkat_meta::storage_layout::canonicalize_storage_root(&supplied)?;
        let first_key = fingerprint(&before)?;
        let (first_definition, _) = load_definition(&workspace, &first_key, None, &paths)?;
        assert!(!supplied.exists());
        fs::create_dir_all(&supplied)?;
        let after = meerkat_meta::storage_layout::canonicalize_storage_root(&supplied)?;
        let second_key = fingerprint(&after)?;
        let (second_definition, _) = load_definition(&workspace, &second_key, None, &paths)?;
        assert_eq!(
            first_key, second_key,
            "directory creation must not change the launch key"
        );
        assert_eq!(
            first_definition, second_definition,
            "the persisted mob definition must stay exact"
        );
        assert_ne!(
            first_key,
            fingerprint(&workspace.join("different-store"))?,
            "a genuinely different storage location must retain a distinct launch key"
        );
        Ok(())
    }

    /// Like `--control-listen`, the HTTP listen address is part of the resume
    /// key: a relaunch asking for a different bind must not resume a live
    /// runtime bound elsewhere.
    #[test]
    fn config_fingerprint_changes_with_http_listen() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let paths = conventional_paths(temp.path());
        let fingerprint = |listen: &str| -> anyhow::Result<String> {
            config_fingerprint(
                temp.path(),
                None,
                false,
                "tux-auto",
                false,
                false,
                temp.path(),
                temp.path(),
                temp.path(),
                None,
                None,
                None,
                listen.parse()?,
                None,
                &paths,
            )
        };
        assert_eq!(fingerprint("127.0.0.1:0")?, fingerprint("127.0.0.1:0")?);
        assert_ne!(fingerprint("127.0.0.1:0")?, fingerprint("0.0.0.0:8080")?);
        Ok(())
    }

    /// The advertised base is reported back from the registry on resume, so a
    /// launch that declares a different one (or drops it) must not resume a
    /// runtime recorded with the previous value: it joins the key beside the
    /// listen address.
    #[test]
    fn config_fingerprint_changes_with_http_public_base_url() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let paths = conventional_paths(temp.path());
        let fingerprint = |base: Option<&str>| -> anyhow::Result<String> {
            config_fingerprint(
                temp.path(),
                None,
                false,
                "tux-auto",
                false,
                false,
                temp.path(),
                temp.path(),
                temp.path(),
                None,
                None,
                None,
                meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN,
                base,
                &paths,
            )
        };
        assert_eq!(
            fingerprint(Some("https://mob.example.com"))?,
            fingerprint(Some("https://mob.example.com"))?
        );
        assert_ne!(
            fingerprint(Some("https://mob.example.com"))?,
            fingerprint(Some("https://other.example.com"))?
        );
        assert_ne!(
            fingerprint(Some("https://mob.example.com"))?,
            fingerprint(None)?
        );
        Ok(())
    }

    #[test]
    fn init_params_parse_console_read_only() -> anyhow::Result<()> {
        let line = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/init",
            "params": {
                "console_read_only": true
            }
        })
        .to_string();

        let (_id, params) = parse_init_request(&line)?;

        assert_eq!(params.console_read_only, Some(true));
        Ok(())
    }

    /// The register's member tools are named by one boolean init parameter;
    /// absent, the launch reads it as off, and a value that is no boolean
    /// refuses the init.
    #[test]
    fn init_params_parse_work_register_tools() -> anyhow::Result<()> {
        let init = |params: serde_json::Value| {
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "meta/init",
                "params": params,
            })
            .to_string()
        };
        let (_id, on) = parse_init_request(&init(serde_json::json!({
            "work_register_tools": true
        })))?;
        assert_eq!(on.work_register_tools, Some(true));
        let (_id, off) = parse_init_request(&init(serde_json::json!({
            "work_register_tools": false
        })))?;
        assert_eq!(off.work_register_tools, Some(false));
        let (_id, absent) = parse_init_request(&init(serde_json::json!({})))?;
        assert_eq!(absent.work_register_tools, None);
        assert!(
            parse_init_request(&init(serde_json::json!({
                "work_register_tools": "yes"
            })))
            .is_err(),
            "a value that is no boolean refuses the init"
        );
        Ok(())
    }

    /// `console_log` is an init param of this gateway, with the name and
    /// meaning of `rpc_gateway`'s `runtime_options.console_log`: the object
    /// goes through the same parser, and what that parser refuses refuses
    /// the init on its id, in words that name this gateway's parameter.
    /// Absent, the launch declares no retention.
    #[test]
    fn init_params_take_console_log_through_the_shared_parser() -> anyhow::Result<()> {
        let init = |params: serde_json::Value| {
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "meta/init",
                "params": params,
            })
            .to_string()
        };
        let (_id, declared) = parse_init_request(&init(serde_json::json!({
            "console_log": { "retention_ms": 2_592_000_000_u64 }
        })))?;
        assert_eq!(
            declared.console_log,
            Some(serde_json::json!({ "retention_ms": 2_592_000_000_u64 }))
        );
        let (_id, absent) = parse_init_request(&init(serde_json::json!({})))?;
        assert_eq!(absent.console_log, None);
        for (console_log, words) in [
            (
                serde_json::json!({ "retention_ms": 3_599_999 }),
                "console_log.retention_ms must be at least 3600000",
            ),
            (
                serde_json::json!({ "retention_ms": "30d" }),
                "console_log.retention_ms must be a whole number of milliseconds",
            ),
            (
                serde_json::json!(2_592_000_000_u64),
                "console_log must be a JSON object",
            ),
            (serde_json::Value::Null, "console_log must be a JSON object"),
            (
                serde_json::json!({ "retention_ms": 3_600_000, "max_frames": 100 }),
                "unsupported console_log fields: max_frames",
            ),
        ] {
            let refused = parse_init_request(&init(serde_json::json!({
                "console_log": console_log
            })))
            .err();
            assert_eq!(
                refused.as_ref().map(|refusal| refusal.request_id.clone()),
                Some(serde_json::json!(9)),
                "{console_log} refuses the init on its id"
            );
            assert!(
                refused
                    .as_ref()
                    .is_some_and(|refusal| refusal.to_string().contains(words)),
                "{console_log}: {refused:?}"
            );
        }
        Ok(())
    }

    /// `console_list_nested_mobs` is an init param of this gateway, with the
    /// name and meaning of `rpc_gateway`'s runtime option: the launch that
    /// sets it to `false` is read as asking for the listing off.
    #[test]
    fn init_params_take_console_list_nested_mobs() -> anyhow::Result<()> {
        let line = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/init",
            "params": {
                "console_list_nested_mobs": false
            }
        })
        .to_string();

        let (_id, params) = parse_init_request(&line)?;

        let read = format!("{params:?}");
        assert!(
            read.contains("console_list_nested_mobs: Some(false)"),
            "the init params hold the option as given: {read}"
        );
        Ok(())
    }

    /// The resume key follows the option: a launch that leaves the listing
    /// on keeps the key a launch without the option has, and one that turns
    /// it off gets a key of its own, so neither resumes the other's runtime.
    #[test]
    fn resume_key_changes_with_console_list_nested_mobs() {
        use meerkat_meta::NestedMobListing::{Hidden, Listed};
        let key = "a-resume-key".to_string();

        assert_eq!(resume_key_with_console_listing(key.clone(), Listed), key);
        let off = resume_key_with_console_listing(key.clone(), Hidden);
        assert_ne!(off, key);
        assert_eq!(
            off,
            resume_key_with_console_listing(key, Hidden),
            "the key of a launch with the listing off is stable"
        );
    }

    /// `console_allowed_origins` is an init param of this gateway, with the
    /// name and the parser of `rpc_gateway`'s runtime option: a list of
    /// origins is taken and kept in the serialized form, an absent value,
    /// `null` and an empty list name none, and a value outside the form of
    /// an origin is refused with its reason.
    #[test]
    fn init_params_take_console_allowed_origins() -> anyhow::Result<()> {
        let origins_of = |params: Value| -> anyhow::Result<Result<Vec<String>, String>> {
            let line = serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "meta/init",
                "params": params,
            })
            .to_string();
            let (_id, params) = parse_init_request(&line)?;
            Ok(meerkat_meta::ConsoleAllowedOrigins::from_json(
                params.console_allowed_origins.as_ref(),
            )
            .map(|origins| origins.iter().map(str::to_string).collect())
            .map_err(|refusal| refusal.to_string()))
        };

        assert_eq!(
            origins_of(serde_json::json!({
                "console_allowed_origins": [
                    "https://console.example.com",
                    "HTTP://127.0.0.1:8080"
                ]
            }))?,
            Ok(vec![
                "https://console.example.com".to_string(),
                "http://127.0.0.1:8080".to_string(),
            ])
        );
        for none in [
            serde_json::json!({}),
            serde_json::json!({ "console_allowed_origins": null }),
            serde_json::json!({ "console_allowed_origins": [] }),
        ] {
            assert_eq!(origins_of(none.clone())?, Ok(Vec::new()), "{none}");
        }
        for (refused, words) in [
            (serde_json::json!(["*"]), "wildcard"),
            (serde_json::json!(["null"]), "`null` is not an origin"),
            (
                serde_json::json!(["https://console.example.com/"]),
                "carries a path",
            ),
            (
                serde_json::json!(["https://person@console.example.com"]),
                "carries credentials",
            ),
            (
                serde_json::json!("https://console.example.com"),
                "must be a list of origin strings",
            ),
        ] {
            let refusal = origins_of(serde_json::json!({
                "console_allowed_origins": refused.clone()
            }))?
            .err()
            .unwrap_or_default();
            assert!(refusal.contains(words), "{refused}: {refusal}");
        }
        Ok(())
    }

    /// The resume key follows the option: a launch that lists no origin
    /// keeps the key a launch without the option has, a launch that lists
    /// origins gets a key of its own, whatever order it names them in, and
    /// another list gets another key. The option joins the resume key
    /// alone: it is no input of `config_fingerprint`, whose form without the
    /// release version seeds the default mob's id, so no launch's
    /// fingerprint and no mob's id moves with it.
    #[test]
    fn resume_key_changes_with_console_allowed_origins() -> anyhow::Result<()> {
        let key = "a-resume-key".to_string();
        let origins =
            |listed: &[&str]| meerkat_meta::ConsoleAllowedOrigins::parse(listed.iter().copied());

        assert_eq!(
            resume_key_with_console_allowed_origins(
                key.clone(),
                &meerkat_meta::ConsoleAllowedOrigins::none()
            ),
            key,
            "a launch that lists no origin keeps the key"
        );
        let two = resume_key_with_console_allowed_origins(
            key.clone(),
            &origins(&["https://west.example.com", "https://east.example.com"])?,
        );
        assert_ne!(two, key);
        assert_eq!(
            two,
            resume_key_with_console_allowed_origins(
                key.clone(),
                &origins(&["https://east.example.com", "https://west.example.com"])?,
            ),
            "the order the launch names its origins in does not change the key"
        );
        assert_ne!(
            two,
            resume_key_with_console_allowed_origins(key, &origins(&["https://west.example.com"])?),
            "another list is another key"
        );
        Ok(())
    }

    /// `META_CONSOLE_LIST_NESTED_MOBS` is the environment twin of the init
    /// param: with no init param the variable decides, read as
    /// `META_CONSOLE_READ_ONLY` is. Unset or empty, the console lists nested
    /// mobs.
    #[test]
    fn console_list_nested_mobs_follows_its_variable_when_the_init_param_is_absent()
    -> anyhow::Result<()> {
        use meerkat_meta::NestedMobListing::{Hidden, Listed};

        for unset in [None, Some(""), Some("  ")] {
            assert_eq!(
                resolve_console_nested_mob_listing(None, unset)?,
                Listed,
                "{unset:?}"
            );
        }
        for on in ["1", "true", "yes", "on", "TRUE", " On "] {
            assert_eq!(
                resolve_console_nested_mob_listing(None, Some(on))?,
                Listed,
                "{on:?}"
            );
        }
        for off in ["0", "false", "no", "off", "False", " OFF "] {
            assert_eq!(
                resolve_console_nested_mob_listing(None, Some(off))?,
                Hidden,
                "{off:?}"
            );
        }
        Ok(())
    }

    /// A value of the variable that is no boolean refuses the launch and
    /// names the variable.
    #[test]
    fn a_console_list_nested_mobs_variable_that_is_no_boolean_refuses_the_launch() {
        let refused = resolve_console_nested_mob_listing(None, Some("sometimes"))
            .err()
            .map(|error| error.to_string());

        assert_eq!(
            refused.as_deref(),
            Some("META_CONSOLE_LIST_NESTED_MOBS must be a boolean value")
        );
    }

    /// The init param wins over the variable, either way round, and the
    /// variable is then not read: a value of it that is no boolean does not
    /// refuse a launch whose init param says which it is.
    #[test]
    fn the_init_param_wins_over_the_console_list_nested_mobs_variable() -> anyhow::Result<()> {
        use meerkat_meta::NestedMobListing::{Hidden, Listed};

        assert_eq!(
            resolve_console_nested_mob_listing(Some(true), Some("false"))?,
            Listed
        );
        assert_eq!(
            resolve_console_nested_mob_listing(Some(false), Some("true"))?,
            Hidden
        );
        assert_eq!(
            resolve_console_nested_mob_listing(Some(false), Some("sometimes"))?,
            Hidden
        );
        Ok(())
    }

    /// `console_mcp` is an init param of this gateway, with the name and
    /// meaning of `rpc_gateway`'s runtime option: the launch that sets it is
    /// read as asking for the console's MCP door.
    #[test]
    fn init_params_take_console_mcp() -> anyhow::Result<()> {
        let line = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/init",
            "params": {
                "console_mcp": true
            }
        })
        .to_string();

        let (_id, params) = parse_init_request(&line)?;

        let read = format!("{params:?}");
        assert!(
            read.contains("console_mcp: Some(true)"),
            "the init params hold the option as given: {read}"
        );
        Ok(())
    }

    /// The registry's resume key follows the option: a launch without the
    /// door keeps the key a launch without the option has, and one that
    /// asks for the door gets a key of its own, so neither is answered by
    /// the other's runtime. Two launches that differ in anything else keep
    /// different keys with the door too.
    #[test]
    fn resume_key_changes_with_console_mcp() {
        let key = "a-resume-key".to_string();

        assert_eq!(resume_key_with_console_mcp(key.clone(), false), key);
        let on = resume_key_with_console_mcp(key.clone(), true);
        assert_ne!(on, key);
        assert_eq!(
            on,
            resume_key_with_console_mcp(key, true),
            "the key of a launch with the door is stable"
        );
        assert_ne!(
            on,
            resume_key_with_console_mcp("another-resume-key".to_string(), true),
            "two launches with the door are still two launches"
        );
    }

    /// `META_CONSOLE_MCP` is the environment twin of the init param: with no
    /// init param the variable decides, read as `META_CONSOLE_READ_ONLY` is.
    /// Unset or empty, the console mounts no door.
    #[test]
    fn console_mcp_follows_its_variable_when_the_init_param_is_absent() -> anyhow::Result<()> {
        for unset in [None, Some(""), Some("  ")] {
            assert!(!resolve_console_mcp(None, unset)?, "{unset:?}");
        }
        for on in ["1", "true", "yes", "on", "TRUE", " On "] {
            assert!(resolve_console_mcp(None, Some(on))?, "{on:?}");
        }
        for off in ["0", "false", "no", "off", "False", " OFF "] {
            assert!(!resolve_console_mcp(None, Some(off))?, "{off:?}");
        }
        Ok(())
    }

    /// A value of the variable that is no boolean refuses the launch and
    /// names the variable.
    #[test]
    fn a_console_mcp_variable_that_is_no_boolean_refuses_the_launch() {
        let refused = resolve_console_mcp(None, Some("sometimes"))
            .err()
            .map(|error| error.to_string());

        assert_eq!(
            refused.as_deref(),
            Some("META_CONSOLE_MCP must be a boolean value")
        );
    }

    /// The init param wins over the variable, either way round, and the
    /// variable is then not read: a value of it that is no boolean does not
    /// refuse a launch whose init param says which it is.
    #[test]
    fn the_init_param_wins_over_the_console_mcp_variable() -> anyhow::Result<()> {
        assert!(resolve_console_mcp(Some(true), Some("false"))?);
        assert!(!resolve_console_mcp(Some(false), Some("true"))?);
        assert!(!resolve_console_mcp(Some(false), Some("sometimes"))?);
        Ok(())
    }

    /// The console this gateway builds lists the members of a mob nested
    /// under its own (a mob a member of its own mob created) unless the
    /// launch turned the listing off: with no option and with
    /// `console_list_nested_mobs: true` the identity list holds the nested
    /// member, with `false` it holds the gateway's own member alone and an
    /// inspection of the nested member answers as one of a member no mob
    /// holds. A mob the host created beside the gateway's own is a mob of
    /// its own: with any of the three, the console of the gateway's own mob
    /// lists neither that mob nor a member of it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_console_lists_nested_mobs_unless_the_launch_turns_the_listing_off()
    -> anyhow::Result<()> {
        use tower::ServiceExt as _;

        fn turn_driven(profile: &str, member: &str) -> SpawnMemberSpec {
            let mut spec =
                SpawnMemberSpec::new(ProfileName::from(profile), AgentIdentity::from(member));
            spec.runtime_mode = Some(meerkat_mob::MobRuntimeMode::TurnDriven);
            spec
        }
        async fn rpc(app: &axum::Router, method: &str, params: Value) -> anyhow::Result<Value> {
            let response = app
                .clone()
                .oneshot(
                    axum::http::Request::post("/console/rpc")
                        .header("Content-Type", "application/json")
                        .body(axum::body::Body::from(
                            json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })
                                .to_string(),
                        ))?,
                )
                .await?;
            let body = axum::body::to_bytes(response.into_body(), 1 << 22).await?;
            Ok(serde_json::from_slice(&body)?)
        }

        let profile = json!({ "model": "gpt-5.5", "runtime_mode": "turn_driven", "tools": { "comms": true } });
        let definition: MobDefinition = serde_json::from_value(
            json!({ "id": "meta-gateway-listing", "profiles": { "worker": profile.clone() } }),
        )?;
        let runtime = meerkat_meta::UnifiedRuntimeBuilder::default()
            .definition(definition)
            .default_llm_client(Arc::new(meerkat_client::TestClient::default()))
            .build()
            .await?;
        runtime
            .mob_handle()
            .ensure_member(turn_driven("worker", "planner"))
            .await?;
        // A mob the gateway's own member created, for that member's session,
        // with one member.
        let mobs = runtime
            .mob_runtime()
            .agent_mob_mcp_state()
            .ok_or_else(|| anyhow!("the runtime carries agent mob tools"))?;
        let team: MobDefinition = serde_json::from_value(
            json!({ "id": "meta-gateway-listing-team", "profiles": { "worker": profile.clone() } }),
        )?;
        let planner_session = runtime
            .mob_handle()
            .resolve_bridge_session_id(&AgentIdentity::from("planner"))
            .await
            .ok_or_else(|| anyhow!("the planner has a bridge session"))?;
        let team = mobs
            .mob_create_definition_with_owner_bridge_session(team, planner_session, true, false)
            .await
            .map_err(|error| anyhow!("{error}"))?;
        mobs.handle_for(&team)
            .await
            .map_err(|error| anyhow!("{error}"))?
            .ensure_member(turn_driven("worker", "aide"))
            .await?;
        // A mob the host created beside the gateway's own, with one member.
        let sibling: MobDefinition = serde_json::from_value(
            json!({ "id": "meta-gateway-listing-sibling", "profiles": { "worker": profile } }),
        )?;
        let sibling = mobs
            .mob_create_definition(sibling)
            .await
            .map_err(|error| anyhow!("{error}"))?;
        mobs.handle_for(&sibling)
            .await
            .map_err(|error| anyhow!("{error}"))?
            .ensure_member(turn_driven("worker", "clerk"))
            .await?;
        let nested = "meta-gateway-listing-team/aide";
        let sibling_member = "meta-gateway-listing-sibling/clerk";
        let absent = "meta-gateway-nowhere/nobody";

        for (param, lists_nested) in [(None, true), (Some(true), true), (Some(false), false)] {
            let app = console_reference_app(
                &runtime,
                runtime_decision_state(ConsoleUiConfig::default(), false),
                resolve_console_nested_mob_listing(param, None)?,
            );
            let listed = rpc(&app, "meta/console/list_identities", json!({})).await?;
            let mut identities: Vec<&str> = listed["result"]["identities"]
                .as_array()
                .ok_or_else(|| anyhow!("the identities array: {listed}"))?
                .iter()
                .filter_map(|record| record["identity"].as_str())
                .collect();
            identities.sort_unstable();
            let expected = if lists_nested {
                vec![nested, "planner"]
            } else {
                vec!["planner"]
            };
            assert_eq!(identities, expected, "console_list_nested_mobs: {param:?}");
            assert!(
                !identities.contains(&sibling_member),
                "no member of a mob the host created is listed ({param:?}): {identities:?}"
            );
            let experience = app
                .clone()
                .oneshot(
                    axum::http::Request::get("/console/experience")
                        .body(axum::body::Body::empty())?,
                )
                .await?;
            let experience: Value = serde_json::from_slice(
                &axum::body::to_bytes(experience.into_body(), 1 << 22).await?,
            )?;
            let mut listed_mobs: Vec<&str> = experience
                .pointer("/topology/live_snapshot/mobs")
                .and_then(Value::as_array)
                .ok_or_else(|| anyhow!("the listed mobs: {experience}"))?
                .iter()
                .filter_map(|mob| mob["mob_id"].as_str())
                .collect();
            listed_mobs.sort_unstable();
            let expected_mobs = if lists_nested {
                vec!["meta-gateway-listing", "meta-gateway-listing-team"]
            } else {
                vec!["meta-gateway-listing"]
            };
            assert_eq!(
                listed_mobs, expected_mobs,
                "the mobs listed, none of them the mob the host created ({param:?})"
            );
            let inspect = |identity: &'static str| {
                let app = app.clone();
                async move {
                    rpc(
                        &app,
                        "meta/console/inspect_identity",
                        json!({ "identity": identity }),
                    )
                    .await
                    .map(|answer| answer.to_string().replace(identity, "<member>"))
                }
            };
            let inspected = inspect(nested).await?;
            if lists_nested {
                assert!(
                    inspected.contains("\"result\""),
                    "the nested member is inspected: {inspected}"
                );
            } else {
                assert_eq!(
                    inspected,
                    inspect(absent).await?,
                    "the nested member answers as a member no mob holds"
                );
            }
        }
        runtime.shutdown().await;
        Ok(())
    }

    #[test]
    fn runtime_decision_state_projects_console_read_only() {
        let state = runtime_decision_state(ConsoleUiConfig::default(), true);

        assert!(state.console.read_only);
    }

    #[test]
    fn runtime_decision_state_is_open_and_keeps_the_tux_session_store_naming() {
        let state = runtime_decision_state(ConsoleUiConfig::default(), false);

        assert!(!state.console.require_app_auth);
        assert_eq!(state.bigquery.dataset, "tux_local");
        assert_eq!(state.bigquery.table, "runtime_events");
        assert!(state.modules.is_empty());
    }

    #[test]
    fn init_params_parse_meerkat_config_path() -> anyhow::Result<()> {
        let line = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "meta/init",
            "params": { "meerkat_config_path": "/etc/example/config.toml" }
        })
        .to_string();

        let (_id, params) = parse_init_request(&line)?;

        assert_eq!(
            params.meerkat_config_path.as_deref(),
            Some(Path::new("/etc/example/config.toml"))
        );
        Ok(())
    }

    const HOST_CONFIG_FIXTURE: &str = "[self_hosted.servers.local]\n\
                                       transport = \"openai_compatible\"\n\
                                       base_url = \"http://127.0.0.1:11434\"\n\
                                       api_style = \"chat_completions\"\n\n\
                                       [self_hosted.models.gemma-4-31b]\n\
                                       server = \"local\"\n\
                                       remote_model = \"gemma4:31b\"\n";

    /// The host config is baked into every agent, so the resume key must
    /// change when its content changes or when it is dropped; otherwise a
    /// re-pointed config.toml resumes a runtime built from the old one (the
    /// dead-knob failure the compaction key already guards against).
    /// `.rkat/` is outside the scanned config roots, so this only holds
    /// because the path is pushed by name.
    #[test]
    fn config_fingerprint_changes_with_meerkat_host_config() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let rkat = temp.path().join(".rkat");
        fs::create_dir_all(&rkat)?;
        let config_toml = rkat.join("config.toml");
        fs::write(&config_toml, HOST_CONFIG_FIXTURE)?;
        let paths = conventional_paths(temp.path());
        assert_eq!(
            paths.meerkat_config_toml.as_deref(),
            Some(config_toml.as_path()),
            "the workspace .rkat/config.toml must be adopted by convention"
        );
        let fingerprint = |paths: &ConventionalPaths| {
            config_fingerprint(
                temp.path(),
                None,
                false,
                "tux-auto",
                false,
                false,
                temp.path(),
                temp.path(),
                temp.path(),
                None,
                None,
                None,
                meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN,
                None,
                paths,
            )
        };

        let first = fingerprint(&paths)?;
        fs::write(&config_toml, HOST_CONFIG_FIXTURE.replace("11434", "8000"))?;
        let second = fingerprint(&paths)?;
        assert_ne!(
            first, second,
            "a changed host config must not resume the previous runtime"
        );

        let mut without = paths;
        without.meerkat_config_toml = None;
        assert_ne!(
            fingerprint(&without)?,
            second,
            "dropping the host config must not resume a runtime built with it"
        );
        Ok(())
    }

    /// One producer for both launch arms: the host config's tables reach the
    /// factory config and the compaction declaration still pins on top.
    #[test]
    fn gateway_agent_config_layers_compaction_over_the_host_config() -> anyhow::Result<()> {
        let mut host = Config::default();
        host.merge_toml_str(HOST_CONFIG_FIXTURE)?;
        host.model_fallback.enabled = Some(false);
        host.model_fallback.policy.trigger_after_attempts = 7;
        let pinned = meerkat_meta::parse_compaction_policy(&json!({
            "auto_compact_threshold": 120_000
        }))
        .map_err(|e| anyhow!("{e}"))?;

        let config = gateway_agent_config(Some(&host), Some(&pinned))?;

        assert_eq!(
            config
                .self_hosted
                .models
                .get("gemma-4-31b")
                .map(|model| model.server.as_str()),
            Some("local")
        );
        assert_eq!(config.compaction.auto_compact_threshold, 120_000);
        assert!(config.compaction.auto_compact_threshold_explicit);
        assert_eq!(config.model_fallback, host.model_fallback);

        let defaulted = gateway_agent_config(None, None)?;
        assert!(defaulted.self_hosted.models.is_empty());
        assert!(!defaulted.model_fallback.is_enabled());
        Ok(())
    }

    /// The built-in default mob takes the id its state directory records,
    /// whatever the launch's seed; without a recorded id it derives one from
    /// the seed; and apart from the id the two definitions are the same.
    #[test]
    fn the_default_mob_takes_the_recorded_id_and_derives_one_only_without_it() -> anyhow::Result<()>
    {
        let temp = tempfile::tempdir()?;
        let paths = conventional_paths(temp.path());
        let recorded = meerkat_mob::MobId::from("tux-0915f1d0");

        let (derived, from_file) = load_definition(temp.path(), "abcdef0123456789", None, &paths)?;
        assert!(!from_file);
        assert_eq!(derived.id.to_string(), "tux-abcdef01");

        for seed in ["abcdef0123456789", "0123456789abcdef"] {
            let (taken, from_file) = load_definition(temp.path(), seed, Some(&recorded), &paths)?;
            assert!(!from_file);
            assert_eq!(taken.id, recorded, "seed {seed}");
            let mut same_but_for_the_id = taken;
            same_but_for_the_id.id = derived.id.clone();
            assert_eq!(same_but_for_the_id, derived, "seed {seed}");
        }
        Ok(())
    }

    /// A definition file names its own mob: the recorded id of the state
    /// directory does not replace the id the operator wrote.
    #[test]
    fn a_definition_file_keeps_its_own_id_over_the_recorded_one() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let config = temp.path().join("config");
        fs::create_dir_all(&config)?;
        fs::write(
            config.join("mob.toml"),
            "[mob]\nid = \"m\"\n\n[profiles.w]\nmodel = \"gpt-5.5\"\n",
        )?;
        let paths = conventional_paths(temp.path());
        let recorded = meerkat_mob::MobId::from("tux-0915f1d0");

        let (definition, from_file) =
            load_definition(temp.path(), "fingerprint", Some(&recorded), &paths)?;
        assert!(from_file);
        assert_eq!(definition.id.to_string(), "m");
        Ok(())
    }

    /// The release version is part of the resume key and not of the default
    /// mob id's seed: two versions give two keys, and the seed is the
    /// fingerprint with no version at all.
    #[test]
    fn the_release_version_is_in_the_resume_key_and_not_in_the_default_id_seed()
    -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let workspace = temp.path().canonicalize()?;
        let paths = conventional_paths(&workspace);
        let fingerprint = |version: Option<&str>| {
            config_fingerprint_for_version(
                &workspace,
                None,
                false,
                "tux-auto",
                true,
                false,
                &workspace,
                &workspace.join("store"),
                &workspace,
                Some(&workspace),
                None,
                None,
                meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN,
                None,
                &paths,
                version,
            )
        };
        let seed = fingerprint(None)?;
        let this_release = fingerprint(Some(env!("CARGO_PKG_VERSION")))?;
        assert_eq!(seed, fingerprint(None)?, "the seed is stable");
        assert_ne!(this_release, fingerprint(Some("0.0.0-next"))?);
        assert_ne!(seed, this_release);
        assert_eq!(
            this_release,
            config_fingerprint(
                &workspace,
                None,
                false,
                "tux-auto",
                true,
                false,
                &workspace,
                &workspace.join("store"),
                &workspace,
                Some(&workspace),
                None,
                None,
                meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN,
                None,
                &paths,
            )?,
            "the resume key is the fingerprint under this build's version"
        );
        Ok(())
    }

    /// `[self_hosted]` in the workspace mob.toml is refused at load with the
    /// typed message that names the file carrying host config, not dropped.
    #[test]
    fn load_definition_refuses_host_config_tables_in_mob_toml() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let config = temp.path().join("config");
        fs::create_dir_all(&config)?;
        fs::write(
            config.join("mob.toml"),
            "[mob]\nid = \"m\"\n\n[profiles.w]\nmodel = \"gpt-5.5\"\n\n\
             [self_hosted.servers.local]\nbase_url = \"http://127.0.0.1:11434\"\n",
        )?;
        let paths = conventional_paths(temp.path());

        let error = load_definition(temp.path(), "fingerprint", None, &paths)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();

        assert!(
            error.contains("[self_hosted]") && error.contains("meerkat_config_path"),
            "{error}"
        );
        Ok(())
    }

    /// A profile `system_prompt` in the workspace mob.toml is refused, and the
    /// init refusal carries meerkat's message and the upgrade note instead of
    /// only "failed to parse <path>".
    #[test]
    fn load_definition_refusal_carries_the_profile_prompt_upgrade_remedy() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let config = temp.path().join("config");
        fs::create_dir_all(&config)?;
        fs::write(
            config.join("mob.toml"),
            "[mob]\nid = \"m\"\n\n[profiles.planner]\nmodel = \"gpt-5.5\"\n\
             system_prompt = \"Plan.\"\n",
        )?;
        let paths = conventional_paths(temp.path());

        let error = load_definition(temp.path(), "fingerprint", None, &paths)
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();

        assert!(
            error.contains("declares 'system_prompt', which a mob profile cannot honour")
                && error.contains("MobKit 0.8.31 and earlier dropped 'system_prompt'")
                && error.contains("so the key had no effect on the members of profile 'planner'")
                && error.contains("removing the key keeps that behaviour"),
            "{error}"
        );
        Ok(())
    }

    /// The provider credentials root is an absolute path, checked at parse:
    /// a relative, empty or non-string root refuses init.
    #[test]
    fn init_params_check_the_provider_credentials_root() -> anyhow::Result<()> {
        let parse = |root: serde_json::Value| {
            parse_init_request(
                &serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "meta/init",
                    "params": { "provider_credentials_root": root }
                })
                .to_string(),
            )
        };

        let (_id, params) = parse(serde_json::json!("/srv/meta/users/a/credentials"))?;
        assert_eq!(
            params.provider_credentials_root.as_deref(),
            Some(Path::new("/srv/meta/users/a/credentials"))
        );
        for refused in [
            serde_json::json!("relative/credentials"),
            serde_json::json!(""),
            serde_json::json!(7),
        ] {
            assert!(
                parse(refused.clone()).is_err(),
                "{refused} must refuse init"
            );
        }
        Ok(())
    }

    #[test]
    fn the_provider_credentials_root_separates_resume_keys() {
        let key = "launch-fingerprint".to_string();
        let a = Path::new("/srv/meta/users/a/credentials");
        let b = Path::new("/srv/meta/users/b/credentials");
        let keyed_a = resume_key_with_provider_credentials_root(key.clone(), Some(a));
        assert_eq!(
            (
                resume_key_with_provider_credentials_root(key.clone(), None),
                keyed_a == key,
                resume_key_with_provider_credentials_root(key.clone(), Some(a)),
                keyed_a == resume_key_with_provider_credentials_root(key.clone(), Some(b)),
            ),
            (key, false, keyed_a, false),
            "without a root the key is unchanged; each root gives its own stable key"
        );
    }

    #[test]
    fn the_flow_editor_host_deploy_opt_in_separates_resume_keys() {
        let key = "launch-fingerprint".to_string();
        let opted_in = resume_key_with_flow_editor_host_deploy(key.clone(), true);
        assert_eq!(
            (
                resume_key_with_flow_editor_host_deploy(key.clone(), false),
                opted_in == key,
                resume_key_with_flow_editor_host_deploy(key.clone(), true),
            ),
            (key, false, opted_in),
            "without the flag the key is unchanged; with it the key differs, stably"
        );
    }

    /// The tool grants' maximum lifetime joins the resume key by its
    /// effective value: a launch that names no maximum and a launch that
    /// names the default of 24 hours keep the key, and every other maximum
    /// gives its own stable key.
    #[test]
    fn the_tool_grant_maximum_separates_resume_keys_by_its_effective_value() -> anyhow::Result<()> {
        use meerkat_meta::tool_grant_options::ToolGrantLaunchOptions;
        let key = "launch-fingerprint".to_string();
        let keyed = |value: Option<serde_json::Value>| -> anyhow::Result<String> {
            let options = ToolGrantLaunchOptions::parse(value.as_ref(), "tool_grants")?;
            Ok(resume_key_with_tool_grant_policy(key.clone(), options))
        };
        let default_ms = meerkat_runtime::tool_grant::ToolGrantPolicy::default().max_lifetime_ms();
        let one_hour = keyed(Some(serde_json::json!({ "max_lifetime_ms": 3_600_000 })))?;
        assert_eq!(
            (
                keyed(None)?,
                keyed(Some(serde_json::json!({})))?,
                keyed(Some(serde_json::json!({ "max_lifetime_ms": default_ms })))?,
                one_hour == key,
                keyed(Some(serde_json::json!({ "max_lifetime_ms": 3_600_000 })))?,
                one_hour == keyed(Some(serde_json::json!({ "max_lifetime_ms": 7_200_000 })))?,
            ),
            (
                key.clone(),
                key.clone(),
                key.clone(),
                false,
                one_hour,
                false
            ),
            "no maximum and the default maximum keep the key; every other maximum has its own"
        );
        Ok(())
    }

    /// Mob announcements join the resume key by their effective settings: a
    /// launch without them and a launch that names them disabled keep the
    /// key; a launch that turns them on has a key of its own, the same
    /// whether it leaves a setting out or names that setting's default, and
    /// another one for every setting that differs.
    #[test]
    fn the_mob_announcement_settings_separate_resume_keys_by_their_effective_values()
    -> anyhow::Result<()> {
        let key = "launch-fingerprint".to_string();
        let keyed = |value: Option<serde_json::Value>| -> anyhow::Result<String> {
            let config = match value.as_ref() {
                Some(value) => {
                    meerkat_meta::mob_announcements::parse_options(value, "mob_announcements")
                        .map_err(|error| anyhow!("{error}"))?
                }
                None => None,
            };
            Ok(resume_key_with_mob_announcements(
                key.clone(),
                config.as_ref(),
            ))
        };
        let defaults = meerkat_meta::mob_announcements::AnnouncementConfig::default();
        let default_count = defaults.policy.max_count;
        let on = keyed(Some(serde_json::json!({ "enabled": true })))?;
        assert_eq!(
            (
                keyed(None)?,
                keyed(Some(serde_json::json!({ "enabled": false })))?,
                keyed(Some(serde_json::json!({
                    "enabled": false,
                    "batch": { "max_count": default_count - 1 }
                })))?,
                on == key,
                keyed(Some(serde_json::json!({ "enabled": true })))?,
                keyed(Some(serde_json::json!({
                    "enabled": true,
                    "batch": { "max_count": default_count },
                    "retention_ms": defaults.retention_ms
                })))?,
                on == keyed(Some(serde_json::json!({
                    "enabled": true,
                    "batch": { "max_count": default_count - 1 }
                })))?,
                on == keyed(Some(serde_json::json!({
                    "enabled": true,
                    "member_tools_in_child_mobs": true
                })))?,
            ),
            (
                key.clone(),
                key.clone(),
                key.clone(),
                false,
                on.clone(),
                on,
                false,
                false
            ),
            "absent and disabled keep the key; enabled has its own, the same with a default \
             named or left out, and another for each setting that differs"
        );
        Ok(())
    }

    /// Declarations have a door after launch (`declarations/apply`), so a
    /// live runtime's declarations are not the ones its launch read. That
    /// door has two kinds of gateway: one whose declarations come from a
    /// sidecar file, where an apply reads that file again, and one without a
    /// sidecar, where an apply carries the declarations, whether the launch
    /// had inline ones or none. The key holds that kind and nothing else of
    /// them: a launch with no declarations and a launch with inline ones
    /// share a key, a sidecar path has its own, each path its own, and their
    /// content never matters, inline or in the sidecar.
    #[test]
    fn the_mob_announcement_declarations_join_the_resume_key_by_their_source_not_their_content()
    -> anyhow::Result<()> {
        let key = "launch-fingerprint".to_string();
        let keyed = |value: serde_json::Value| -> anyhow::Result<String> {
            let config =
                meerkat_meta::mob_announcements::parse_options(&value, "mob_announcements")
                    .map_err(|error| anyhow!("{error}"))?;
            anyhow::ensure!(config.is_some(), "the row's options are enabled");
            Ok(resume_key_with_mob_announcements(
                key.clone(),
                config.as_ref(),
            ))
        };
        let inline = |revision: u64| serde_json::json!({ "enabled": true, "declarations": { "revision": revision } });
        let directory = tempfile::tempdir()?;
        let first_sidecar = directory.path().join("declarations.json");
        let second_sidecar = directory.path().join("other-declarations.json");
        let write = |path: &Path, revision: u64| {
            std::fs::write(
                path,
                serde_json::json!({ "revision": revision }).to_string(),
            )
        };
        let sidecar =
            |path: &Path| serde_json::json!({ "enabled": true, "declarations_path": path });

        let none = keyed(serde_json::json!({ "enabled": true }))?;
        let inline_first = keyed(inline(1))?;
        let inline_changed = keyed(inline(2))?;
        write(&first_sidecar, 1)?;
        write(&second_sidecar, 1)?;
        let sidecar_first = keyed(sidecar(&first_sidecar))?;
        let other_sidecar = keyed(sidecar(&second_sidecar))?;
        write(&first_sidecar, 2)?;
        let sidecar_changed = keyed(sidecar(&first_sidecar))?;

        assert_eq!(
            (inline_changed, sidecar_changed),
            (inline_first.clone(), sidecar_first.clone()),
            "a change of the declarations' content, inline or in the sidecar, keeps the key"
        );
        assert_eq!(
            inline_first, none,
            "a launch with no declarations and a launch with inline ones share a key: an apply \
             carries declarations to either"
        );
        let sources = [&key, &none, &sidecar_first, &other_sidecar];
        let distinct: std::collections::BTreeSet<&String> = sources.iter().copied().collect();
        assert_eq!(
            distinct.len(),
            sources.len(),
            "no announcements, announcements without a sidecar and each sidecar path have a \
             key each: {sources:?}"
        );
        Ok(())
    }

    /// The announcement settings join the resume key through the
    /// configuration's text form, so the key holds a setting only while that
    /// form shows the setting's whole value. This row holds that member by
    /// member. Every member of the configuration, and of the three parts it
    /// nests, is named here once without a rest pattern, so a member added
    /// to any of them stops this row from compiling until it is named and
    /// given a changed value below. A change of each member alone then has
    /// to change the key, and no two changes may share a key: a member whose
    /// text form hides or shortens its value fails here. The declarations
    /// are the one member left out: of them only a sidecar's path joins the
    /// key, which the row above holds.
    #[test]
    fn every_member_of_the_mob_announcement_settings_changes_the_resume_key() -> anyhow::Result<()>
    {
        use meerkat_meta::mob_announcements::AnnouncementConfig;
        use meerkat_meta::mob_announcements::sources::{AudienceGrant, UnhandledPolicy};
        use meerkat_meta::mob_announcements::tools::MemberLimits;
        use meerkat_meta::mob_announcements::types::{ChildMemberLimits, MobId, SealingPolicy};

        let base = AnnouncementConfig::default();
        let AnnouncementConfig {
            policy:
                SealingPolicy {
                    max_count,
                    max_bytes,
                    max_delay_ms,
                    min_wake_interval_ms,
                },
            retention_ms,
            settle_check_min_ms,
            settle_check_max_ms,
            member_limits:
                MemberLimits {
                    announcements_per_minute,
                    announcement_bytes_per_minute,
                    subscriptions,
                    topics_per_subscription,
                },
            peer_request_window_ms,
            child_limits:
                ChildMemberLimits {
                    subscriptions: child_subscriptions,
                    per_mob,
                },
            member_tools_in_child_mobs,
            on_unhandled,
            renotify_after_ms,
            health_audience,
            handled_unverified_threshold,
            declarations: _,
        } = base.clone();
        assert_eq!(
            (on_unhandled, health_audience.len()),
            (UnhandledPolicy::Report, 0),
            "the defaults the changed values below differ from"
        );
        let policy = |policy: SealingPolicy| AnnouncementConfig {
            policy,
            ..base.clone()
        };
        let member_limits = |member_limits: MemberLimits| AnnouncementConfig {
            member_limits,
            ..base.clone()
        };
        let child_limits = |child_limits: ChildMemberLimits| AnnouncementConfig {
            child_limits,
            ..base.clone()
        };
        let audience = AudienceGrant::Role {
            mob_id: MobId::new("resume-key-row").map_err(|error| anyhow!("{error:?}"))?,
            role: "worker".to_string(),
        };
        let changed: Vec<(&str, AnnouncementConfig)> = vec![
            (
                "batch.max_count",
                policy(SealingPolicy {
                    max_count: max_count + 1,
                    ..base.policy
                }),
            ),
            (
                "batch.max_bytes",
                policy(SealingPolicy {
                    max_bytes: max_bytes + 1,
                    ..base.policy
                }),
            ),
            (
                "batch.max_delay_ms",
                policy(SealingPolicy {
                    max_delay_ms: max_delay_ms + 1,
                    ..base.policy
                }),
            ),
            (
                "batch.min_wake_interval_ms",
                policy(SealingPolicy {
                    min_wake_interval_ms: min_wake_interval_ms + 1,
                    ..base.policy
                }),
            ),
            (
                "retention_ms",
                AnnouncementConfig {
                    retention_ms: retention_ms + 1,
                    ..base.clone()
                },
            ),
            (
                "settle_check_min_ms",
                AnnouncementConfig {
                    settle_check_min_ms: settle_check_min_ms + 1,
                    ..base.clone()
                },
            ),
            (
                "settle_check_max_ms",
                AnnouncementConfig {
                    settle_check_max_ms: settle_check_max_ms + 1,
                    ..base.clone()
                },
            ),
            (
                "member_limits.announcements_per_minute",
                member_limits(MemberLimits {
                    announcements_per_minute: announcements_per_minute + 1,
                    ..base.member_limits
                }),
            ),
            (
                "member_limits.announcement_bytes_per_minute",
                member_limits(MemberLimits {
                    announcement_bytes_per_minute: announcement_bytes_per_minute + 1,
                    ..base.member_limits
                }),
            ),
            (
                "member_limits.subscriptions",
                member_limits(MemberLimits {
                    subscriptions: subscriptions + 1,
                    ..base.member_limits
                }),
            ),
            (
                "member_limits.topics_per_subscription",
                member_limits(MemberLimits {
                    topics_per_subscription: topics_per_subscription + 1,
                    ..base.member_limits
                }),
            ),
            (
                "peer_request_window_ms",
                AnnouncementConfig {
                    peer_request_window_ms: peer_request_window_ms + 1,
                    ..base.clone()
                },
            ),
            (
                "child_member_limits.subscriptions",
                child_limits(ChildMemberLimits {
                    subscriptions: child_subscriptions + 1,
                    ..base.child_limits
                }),
            ),
            (
                "child_member_limits.per_mob",
                child_limits(ChildMemberLimits {
                    per_mob: per_mob + 1,
                    ..base.child_limits
                }),
            ),
            (
                "member_tools_in_child_mobs",
                AnnouncementConfig {
                    member_tools_in_child_mobs: !member_tools_in_child_mobs,
                    ..base.clone()
                },
            ),
            (
                "on_unhandled",
                AnnouncementConfig {
                    on_unhandled: UnhandledPolicy::Hold,
                    ..base.clone()
                },
            ),
            (
                "renotify_after_ms",
                AnnouncementConfig {
                    renotify_after_ms: renotify_after_ms + 1,
                    ..base.clone()
                },
            ),
            (
                "health_audience",
                AnnouncementConfig {
                    health_audience: vec![audience],
                    ..base.clone()
                },
            ),
            (
                "handled_unverified_threshold",
                AnnouncementConfig {
                    handled_unverified_threshold: handled_unverified_threshold + 1,
                    ..base.clone()
                },
            ),
        ];

        let key = "launch-fingerprint".to_string();
        let keyed = |config: &AnnouncementConfig| {
            resume_key_with_mob_announcements(key.clone(), Some(config))
        };
        let unchanged = keyed(&base);
        let keys: Vec<(&str, String)> = changed
            .iter()
            .map(|(member, config)| (*member, keyed(config)))
            .collect();
        let kept: Vec<&str> = keys
            .iter()
            .filter(|(_, changed_key)| *changed_key == unchanged)
            .map(|(member, _)| *member)
            .collect();
        assert_eq!(
            kept,
            Vec::<&str>::new(),
            "a change of each of these members alone left the resume key as it was"
        );
        let distinct: std::collections::BTreeSet<&String> =
            keys.iter().map(|(_, changed_key)| changed_key).collect();
        assert_eq!(
            distinct.len(),
            keys.len(),
            "two changed members share a resume key: {keys:?}"
        );
        Ok(())
    }

    /// The identity substrate joins the resume key only where a launch turns
    /// it off: a launch that leaves it on, named or not, keeps the key.
    #[test]
    fn the_identity_first_switch_separates_resume_keys_only_where_it_is_off() {
        let key = "launch-fingerprint".to_string();
        let resolved = |param: Option<bool>| {
            resume_key_with_identity_first(key.clone(), param.unwrap_or(true))
        };
        let off = resolved(Some(false));
        assert_eq!(
            (
                resolved(None),
                resolved(Some(true)),
                off == key,
                resolved(Some(false))
            ),
            (key.clone(), key.clone(), false, off),
            "left on, named or not, the key is unchanged; off, the key differs, stably"
        );
    }

    /// The three settings join one key independently: each changes the key
    /// the other two left, so no two of the eight combinations share a key.
    #[test]
    fn the_three_policy_settings_join_the_resume_key_independently() -> anyhow::Result<()> {
        use meerkat_meta::tool_grant_options::ToolGrantLaunchOptions;
        let grants = ToolGrantLaunchOptions::parse(
            Some(&serde_json::json!({ "max_lifetime_ms": 3_600_000 })),
            "tool_grants",
        )?;
        let announcements = meerkat_meta::mob_announcements::parse_options(
            &serde_json::json!({ "enabled": true }),
            "mob_announcements",
        )
        .map_err(|error| anyhow!("{error}"))?;
        let mut keys = std::collections::BTreeSet::new();
        for with_grants in [false, true] {
            for with_announcements in [false, true] {
                for identity_first in [true, false] {
                    let key = resume_key_with_tool_grant_policy(
                        "launch-fingerprint".to_string(),
                        grants.filter(|_| with_grants),
                    );
                    let key = resume_key_with_mob_announcements(
                        key,
                        announcements.as_ref().filter(|_| with_announcements),
                    );
                    keys.insert(resume_key_with_identity_first(key, identity_first));
                }
            }
        }
        assert_eq!(keys.len(), 8, "eight combinations, eight keys: {keys:?}");
        assert!(
            keys.contains("launch-fingerprint"),
            "the launch that sets none of the three keeps the key it had"
        );
        Ok(())
    }

    /// A launch that turns the register's member tools on never shares a
    /// resume key with one that does not; a launch without the option keeps
    /// the key it had.
    #[test]
    fn the_work_register_tools_option_separates_resume_keys() {
        let key = "launch-fingerprint".to_string();
        let turned_on = resume_key_with_work_register_tools(key.clone(), true);
        assert_eq!(
            (
                resume_key_with_work_register_tools(key.clone(), false),
                turned_on == key,
                resume_key_with_work_register_tools(key.clone(), true),
            ),
            (key, false, turned_on),
            "without the option the key is unchanged; with it the key differs, stably"
        );
    }

    /// A launch that carries a work order exchange declaration never shares
    /// a resume key with a launch that carries none, or with one that
    /// carries another document; a launch that carries none keeps the key
    /// it had.
    #[test]
    fn the_work_order_exchange_declaration_separates_resume_keys() {
        let key = "launch-fingerprint".to_string();
        let one = "[work_order_exchange]\nrevision = 1\n";
        let another = "[work_order_exchange]\nrevision = 2\n";
        let with_one = resume_key_with_work_order_exchange(key.clone(), Some(one));
        let with_another = resume_key_with_work_order_exchange(key.clone(), Some(another));
        assert_eq!(
            (
                resume_key_with_work_order_exchange(key.clone(), None),
                with_one == key,
                with_one == with_another,
                resume_key_with_work_order_exchange(key.clone(), Some(one)),
            ),
            (key, false, false, with_one),
            "no declaration keeps the key; one changes it, by its document, stably"
        );
    }

    /// The launch path joins the five settings through one function and in
    /// one order: the three policy settings first, then the two work order
    /// options. A launch that sets one of the three and one of the two gets
    /// the key of the five joins chained in that order, which is another
    /// key than the same two joins the other way round. A launch that sets
    /// none of the work order options gets the key the three policy
    /// settings give it, byte for byte, and a launch that sets none of the
    /// three gets the key the two work order options give it. A launch that
    /// sets all five gets the five joins chained in the path's order, with
    /// the tool grants and the announcements in it, and the three policy
    /// settings in another order among themselves give another key.
    #[test]
    fn the_launch_path_joins_the_five_resume_key_settings_in_one_order() -> anyhow::Result<()> {
        use meerkat_meta::tool_grant_options::ToolGrantLaunchOptions;
        let key = "launch-fingerprint".to_string();
        let document = "[work_order_exchange]\nrevision = 1\n";
        let grants = ToolGrantLaunchOptions::parse(
            Some(&serde_json::json!({ "max_lifetime_ms": 3_600_000 })),
            "tool_grants",
        )?;
        let announcements = meerkat_meta::mob_announcements::parse_options(
            &serde_json::json!({ "enabled": true }),
            "mob_announcements",
        )
        .map_err(|error| anyhow!("{error}"))?;
        // What the launch path calls, for a launch that leaves the tool
        // grants and the announcements at their defaults.
        let on_the_path = |identity_first: bool, register_tools: bool, exchange: Option<&str>| {
            resume_key_with_launch_settings(
                key.clone(),
                None,
                None,
                identity_first,
                register_tools,
                exchange,
            )
        };
        // The three policy settings chained by hand, in the path's order.
        let policy_settings = |identity_first: bool| {
            resume_key_with_identity_first(
                resume_key_with_mob_announcements(
                    resume_key_with_tool_grant_policy(key.clone(), None),
                    None,
                ),
                identity_first,
            )
        };
        // The two work order options chained by hand behind a key, in the
        // path's order.
        let work_order_options = |behind: String, register_tools: bool, exchange: Option<&str>| {
            resume_key_with_work_order_exchange(
                resume_key_with_work_register_tools(behind, register_tools),
                exchange,
            )
        };

        let with_the_tools = on_the_path(false, true, None);
        assert_eq!(
            with_the_tools,
            work_order_options(policy_settings(false), true, None),
            "the identity substrate off and the register's tools on: the five joins in the \
             path's order"
        );
        assert_ne!(
            with_the_tools,
            resume_key_with_identity_first(
                resume_key_with_work_register_tools(key.clone(), true),
                false
            ),
            "the register's tools joined before the identity substrate is another key"
        );
        let with_the_document = on_the_path(false, false, Some(document));
        assert_eq!(
            with_the_document,
            work_order_options(policy_settings(false), false, Some(document)),
            "the identity substrate off and an exchange declaration: the five joins in the \
             path's order"
        );
        assert_ne!(
            with_the_document,
            resume_key_with_identity_first(
                resume_key_with_work_order_exchange(key.clone(), Some(document)),
                false
            ),
            "the exchange declaration joined before the identity substrate is another key"
        );
        let with_both_options = on_the_path(true, true, Some(document));
        assert_eq!(
            with_both_options,
            work_order_options(key.clone(), true, Some(document)),
            "none of the three policy settings: the key the two work order options give"
        );
        assert_ne!(
            with_both_options,
            resume_key_with_work_register_tools(
                resume_key_with_work_order_exchange(key.clone(), Some(document)),
                true
            ),
            "the exchange declaration joined before the register's tools is another key"
        );
        // All three policy settings set, chained by hand in the path's
        // order: the tool grants, the announcements, the identity substrate.
        let all_three = resume_key_with_identity_first(
            resume_key_with_mob_announcements(
                resume_key_with_tool_grant_policy(key.clone(), grants),
                announcements.as_ref(),
            ),
            false,
        );
        assert_eq!(
            resume_key_with_launch_settings(
                key.clone(),
                grants,
                announcements.as_ref(),
                false,
                true,
                Some(document),
            ),
            work_order_options(all_three.clone(), true, Some(document)),
            "all five set: the five joins in the path's order"
        );
        assert_eq!(
            resume_key_with_launch_settings(
                key.clone(),
                grants,
                announcements.as_ref(),
                false,
                false,
                None,
            ),
            all_three,
            "the three policy settings set and none of the work order options: the key the \
             three give"
        );
        assert_ne!(
            all_three,
            resume_key_with_identity_first(
                resume_key_with_tool_grant_policy(
                    resume_key_with_mob_announcements(key.clone(), announcements.as_ref()),
                    grants,
                ),
                false,
            ),
            "the announcements joined before the tool grants is another key"
        );
        assert_ne!(
            all_three,
            resume_key_with_mob_announcements(
                resume_key_with_identity_first(
                    resume_key_with_tool_grant_policy(key.clone(), grants),
                    false,
                ),
                announcements.as_ref(),
            ),
            "the identity substrate joined before the announcements is another key"
        );
        let with_the_substrate_off = on_the_path(false, false, None);
        assert_eq!(
            with_the_substrate_off,
            policy_settings(false),
            "none of the work order options: the key the three policy settings give"
        );
        assert_ne!(
            with_the_substrate_off, key,
            "the identity substrate off is a setting of the launch"
        );
        assert_eq!(
            on_the_path(true, false, None),
            key,
            "a launch that sets none of the five keeps the key it had"
        );
        Ok(())
    }

    #[test]
    fn config_fingerprint_changes_with_console_read_only() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let paths = conventional_paths(temp.path());

        let writable = config_fingerprint(
            temp.path(),
            None,
            false,
            "tux-auto",
            false,
            false,
            temp.path(),
            temp.path(),
            temp.path(),
            None,
            None,
            None,
            meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN,
            None,
            &paths,
        )?;
        let read_only = config_fingerprint(
            temp.path(),
            None,
            false,
            "tux-auto",
            false,
            true,
            temp.path(),
            temp.path(),
            temp.path(),
            None,
            None,
            None,
            meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN,
            None,
            &paths,
        )?;

        assert_ne!(writable, read_only);
        Ok(())
    }

    /// A launch that changes the compaction policy must not resume a runtime
    /// built with the previous one: the policy is baked into every agent the
    /// runtime constructs, so reuse would silently keep the old trigger.
    #[test]
    fn config_fingerprint_changes_with_compaction_policy() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        let paths = conventional_paths(temp.path());
        let pinned = meerkat_meta::parse_compaction_policy(&json!({
            "auto_compact_threshold": 120_000
        }))
        .map_err(|e| anyhow!("{e}"))?;
        let lower = meerkat_meta::parse_compaction_policy(&json!({
            "auto_compact_threshold": 60_000
        }))
        .map_err(|e| anyhow!("{e}"))?;

        let inherited = config_fingerprint(
            temp.path(),
            None,
            false,
            "tux-auto",
            false,
            false,
            temp.path(),
            temp.path(),
            temp.path(),
            None,
            None,
            None,
            meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN,
            None,
            &paths,
        )?;
        let pinned_key = config_fingerprint(
            temp.path(),
            None,
            false,
            "tux-auto",
            false,
            false,
            temp.path(),
            temp.path(),
            temp.path(),
            None,
            Some(&pinned),
            None,
            meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN,
            None,
            &paths,
        )?;
        let lower_key = config_fingerprint(
            temp.path(),
            None,
            false,
            "tux-auto",
            false,
            false,
            temp.path(),
            temp.path(),
            temp.path(),
            None,
            Some(&lower),
            None,
            meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN,
            None,
            &paths,
        )?;

        assert_ne!(
            inherited, pinned_key,
            "pinning a threshold must not resume an inheriting runtime"
        );
        assert_ne!(
            pinned_key, lower_key,
            "two different thresholds must not share a runtime"
        );
        let wider = meerkat_meta::parse_compaction_policy(&json!({
            "auto_compact_threshold": 120_000,
            "history_retained_rewrites": 128
        }))
        .map_err(|e| anyhow!("{e}"))?;
        let wider_key = config_fingerprint(
            temp.path(),
            None,
            false,
            "tux-auto",
            false,
            false,
            temp.path(),
            temp.path(),
            temp.path(),
            None,
            Some(&wider),
            None,
            meerkat_meta::gateway_composition::DEFAULT_GATEWAY_HTTP_LISTEN,
            None,
            &paths,
        )?;
        assert_ne!(
            pinned_key, wider_key,
            "two different transcript retention windows must not share a runtime"
        );
        Ok(())
    }

    /// The text report says "Nothing to migrate." for a directory the
    /// predicate reads as native, and only then.
    #[test]
    fn the_native_report_says_nothing_to_migrate_only_for_a_native_directory() -> anyhow::Result<()>
    {
        use meerkat_meta::storage_migrate_native::{
            NATIVE_MIGRATION_JOURNAL_FILE_NAME, NativeLayoutStatus, NativeMigrateRequest,
            migrate_state_dir_native,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let census = |dir: &Path| {
            runtime.block_on(migrate_state_dir_native(&NativeMigrateRequest::new(
                dir,
                meerkat_meta::MigrateMode::DryRun,
            )))
        };

        let native = tempfile::tempdir()?;
        let report = census(native.path());
        assert!(
            matches!(report.layout, Some(NativeLayoutStatus::Native)),
            "{report:?}"
        );
        let text = native_migrate_report_text(&report);
        assert!(text.ends_with("Nothing to migrate.\n"), "{text}");

        let unfinished = tempfile::tempdir()?;
        std::fs::write(
            unfinished.path().join(NATIVE_MIGRATION_JOURNAL_FILE_NAME),
            b"{}",
        )?;
        let report = census(unfinished.path());
        let text = native_migrate_report_text(&report);
        assert!(!text.contains("Nothing to migrate."), "{text}");
        assert!(text.contains("MigrationIncomplete"), "{text}");
        Ok(())
    }

    /// The text report names the remedy under each mob-store refusal: the
    /// --mob-store a foreign store's manifest asks for, and what to do when
    /// the directory's own store's manifest is there without the store.
    #[test]
    fn the_native_report_names_the_mob_store_remedies() -> anyhow::Result<()> {
        use meerkat_meta::storage_migrate_native::{
            NativeMigrateRequest, migrate_state_dir_native,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let parent = tempfile::tempdir()?;
        let state = parent.path().join("state");
        std::fs::create_dir(&state)?;
        for file in ["runtime.sqlite", "sessions.sqlite3"] {
            std::fs::write(state.join(file), b"")?;
        }
        let census = || {
            runtime.block_on(migrate_state_dir_native(&NativeMigrateRequest::new(
                &state,
                meerkat_meta::MigrateMode::DryRun,
            )))
        };

        std::fs::write(state.join("mob.sqlite3.composition.json"), b"{}")?;
        let text = native_migrate_report_text(&census());
        assert!(
            text.contains(&format!(
                "\n      remedy: pass --mob-store {}\n",
                state.join("mob.sqlite3").display()
            )),
            "{text}"
        );

        std::fs::remove_file(state.join("mob.sqlite3.composition.json"))?;
        std::fs::write(state.join("event_log.sqlite3.composition.json"), b"{}")?;
        let text = native_migrate_report_text(&census());
        assert!(text.contains("MobStoreManifestWithoutStore"), "{text}");
        assert!(
            text.contains(&format!(
                "\n      remedy: restore {}, or pass --mob-store <path> naming where that \
                 store is now\n",
                state.join("event_log.sqlite3").display()
            )),
            "{text}"
        );
        Ok(())
    }

    /// The text report names the mob storage the census read: in memory
    /// when the directory holds no mob store, else the store's path.
    #[test]
    fn the_native_report_names_the_mob_storage_it_read() -> anyhow::Result<()> {
        use meerkat_meta::storage_migrate_native::{
            NativeMigrateRequest, migrate_state_dir_native,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let parent = tempfile::tempdir()?;
        let state = parent.path().join("state");
        std::fs::create_dir(&state)?;
        for file in ["runtime.sqlite", "sessions.sqlite3"] {
            std::fs::write(state.join(file), b"")?;
        }
        let census = || {
            runtime.block_on(migrate_state_dir_native(&NativeMigrateRequest::new(
                &state,
                meerkat_meta::MigrateMode::DryRun,
            )))
        };
        let text = native_migrate_report_text(&census());
        assert!(text.contains("\n  mob storage: in memory\n"), "{text}");

        let store = state.join("event_log.sqlite3");
        std::fs::write(&store, b"")?;
        let text = native_migrate_report_text(&census());
        assert!(
            text.contains(&format!("\n  mob storage: {}\n", store.display())),
            "{text}"
        );
        Ok(())
    }
}
