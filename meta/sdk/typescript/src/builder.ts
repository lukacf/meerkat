/**
 * Meta builder chain — chainable configuration for the runtime.
 *
 * @example
 * ```ts
 * import { Meta } from "@rkat/meta-sdk";
 *
 * const rt = await Meta.builder()
 *   .mob("config/mob.toml")
 *   .sessionService(builder)
 *   .rosterProvider(myRoster)
 *   .build();
 *
 * const handle = rt.mobHandle();
 * const status = await handle.status();
 * ```
 */

import { existsSync, lstatSync } from "node:fs";
import type { SessionAgentBuilder, ErrorCallback, ScheduleFireHandler } from "./agent-builder.js";
import { GatewayStartupCleanupError, isRpcError } from "./errors.js";
import {
  validateAuthBindingRef,
  validateNativeRealm,
  validateToolArtifactRef,
  type AuthBindingRef,
  type NativeRealm,
  type ToolArtifactRef,
} from "./models.js";
import type { MetaRuntime } from "./runtime.js";
import type { DecisionIngressDeclaration } from "./decisions.js";
import type { ConsoleVoiceGatewayConfig, ExperimentalLiveGatewayConfig, OpenAiLiveStdioConfig } from "./live.js";
import type { JobCredentialResolver } from "./jobs.js";
import { checkedInitProgressHandler } from "./transport.js";
import type { GatewayTransportFactory, InitProgressHandler } from "./transport.js";
import type {
  RosterProvider,
  AgentCustomizer,
  TopologyProvider,
} from "./types.js";

// -- agentMemory() key whitelists ------------------------------------------
// Mirror the gateway's supported-field lists (rpc_gateway.rs); the runtime
// checks exist so plain-JS callers fail loud on typos the way TS callers do
// at compile time.

/** The shortest console log retention a gateway takes: one hour. */
const CONSOLE_LOG_MIN_RETENTION_MS = 60 * 60 * 1_000;

const AGENT_MEMORY_KEYS = new Set([
  "enabled",
  "realm",
  "selection",
  "maxEntries",
  "recallTimeoutMs",
  "recallFailurePolicy",
  "instructionHeader",
  "perTurnInjection",
  "defangInbound",
  "store",
  "llmWrites",
  "recorderTool",
  "contentTrust",
  "selector",
  "operatorScope",
  "ownMemoryOnlyProfiles",
  "distiller",
  "steward",
  "hygienist",
]);

const CONTENT_TRUST_KEYS = new Set([
  "trustedMcpServers",
  "untrustedTools",
  "trustedTools",
]);

const DISTILLER_KEYS = new Set([
  "enabled",
  "guidance",
  "runsPerHour",
  "minInteractions",
  "maxOutputTokens",
  "max_output_tokens",
  "model",
]);

const STEWARD_KEYS = new Set([
  "enabled",
  "cadence",
  "guidance",
  "model",
  "perMob",
  "runsPerDay",
  "minSignals",
  "maxOutputTokens",
  "max_output_tokens",
  "writeScopes",
  "promotionGate",
]);

const PROMOTION_GATE_KEYS = new Set([
  "requestedApprover",
  "approvalTimeoutMs",
]);

const HYGIENIST_KEYS = new Set([
  "enabled",
  "runsPerDay",
  "model",
  "maxOutputTokens",
  "max_output_tokens",
]);

function rejectUnknownKeys(
  config: object,
  known: Set<string>,
  context: string,
): void {
  const unknown = Object.keys(config).filter((key) => !known.has(key)).sort();
  if (unknown.length > 0) {
    throw new Error(
      `${context} got unsupported option(s): ${unknown.join(", ")}`,
    );
  }
}

/**
 * The output-token ceiling of one agent memory stage, under either spelling
 * its options take: `maxOutputTokens`, or the gateway's own key
 * `max_output_tokens`. Both spellings with different values are refused:
 * neither is the caller's word more than the other.
 */
function stageMaxOutputTokens(stage: object, context: string): unknown {
  const options = stage as {
    maxOutputTokens?: unknown;
    max_output_tokens?: unknown;
  };
  const camel = options.maxOutputTokens;
  const snake = options.max_output_tokens;
  if (camel !== undefined && snake !== undefined && camel !== snake) {
    throw new Error(
      `${context} got maxOutputTokens and max_output_tokens with different values; give one of them`,
    );
  }
  return camel !== undefined ? camel : snake;
}

// -- Builder config -------------------------------------------------------

/** What a fork of a member with activated host instructions does with them. */
export type ForkInstructionPolicy =
  | "require_explicit_activation"
  | "reactivate_inherited"
  | "refuse";

/**
 * How the mob materializes its seated members when it starts
 * (`runtime_options.member_restore`).
 */
export type MemberRestore = "on_demand" | "on_demand_verified" | "eager";

export interface MetaBuilderConfig {
  mobConfigPath: string | null;
  /** Opaque prepared application bytes and their declared digest; transport only. */
  preparedApplication?: { bundle: Uint8Array; digest: string } | null;
  /**
   * Revision the stored mob definition must have for this boot's definition
   * to replace it (`runtime_options.declare_spec_update`); `null` declares
   * no update.
   */
  declareSpecUpdateExpectedRevision?: number | null;
  sessionBuilder: SessionAgentBuilder | null;
  errorCallback: ErrorCallback | null;
  eventLog: unknown;
  runtimeStore: unknown;
  consoleConfigPath: string | null;
  accessConfigPath: string | null;
  meerkatConfigPath: string | null;
  /** `runtime_options.provider_credentials_root`; absent or `null` sends nothing. */
  providerCredentialsRoot?: string | null;
  /** `runtime_options.session_identity_config_root`; absent or `null` sends nothing. */
  sessionIdentityConfigRoot?: string | null;
  /** `runtime_options.native_realm`; absent or `null` sends nothing. */
  nativeRealm?: NativeRealm | null;
  /** `runtime_options.member_auth_binding`; absent or `null` sends nothing. */
  memberAuthBinding?: AuthBindingRef | null;
  httpListen: string | null;
  httpPublicBaseUrl: string | null;
  allowRemote: boolean | null;
  consoleRequireAppAuth: boolean | null;
  consoleReadOnly: boolean | null;
  /** `runtime_options.console_allowed_origins`; absent, `null` or empty sends nothing. */
  consoleAllowedOrigins?: readonly string[] | null;
  /** `runtime_options.console_list_nested_mobs`; `null` sends nothing. */
  consoleListNestedMobs: boolean | null;
  /** `runtime_options.console_mcp`; absent or `null` sends nothing. */
  consoleMcp?: boolean | null;
  /** `runtime_options.console_log.retention_ms`; `null` sends nothing. */
  consoleLogRetentionMs: number | null;
  consoleFetchTimeoutMs: number | null;
  demoLlm: boolean;
  memberCommsAddress: string | null;
  gatingConfigPath: string | null;
  routingConfigPath: string | null;
  /** Named deterministic schedule targets; an empty or absent list sends nothing. */
  hostRunnables?: string[];
  /** Host-local handlers copied into each runtime before its initial connect. */
  scheduleFireHandlers?: ReadonlyMap<string, ScheduleFireHandler>;
  workgraphEnabled: boolean | string | null;
  /** `runtime_options.mob_announcements`, sent as given; absent or `null` sends nothing. */
  mobAnnouncements?: Record<string, unknown> | null;
  /** `runtime_options.fork_instruction_policy`; `null` sends nothing (the gateway default). */
  forkInstructionPolicy: ForkInstructionPolicy | null;
  /** `runtime_options.decisions` ingresses; absent or `null` sends nothing. */
  decisionIngresses?: DecisionIngressDeclaration[] | null;
  /** `runtime_options.identity_creation`, sent as given; absent or `null` sends nothing. */
  identityCreation?: Record<string, unknown> | null;
  /** `runtime_options.member_restore`; absent or `null` sends nothing (on demand). */
  memberRestore?: MemberRestore | null;
  memoryConfig: unknown;
  agentMemoryConfig: unknown;
  authConfig: unknown;
  implicitDelegateIdleRetireSecs: number | null | undefined;
  maxSessions: number | null;
  /** Artifacts this host installed; `null` selects none. */
  installedArtifacts?: ToolArtifactRef[] | null;
  gatewayTimeoutMs: number | null;
  gatewayBin: string | null;
  /** Builds the gateway transport on each connect; `null` uses the default. */
  gatewayTransportFactory?: GatewayTransportFactory | null;
  /**
   * Caller cap, in milliseconds, on waiting for an accepted `meta/init` to
   * settle. `null` waits until the gateway settles, exits, or the reader
   * fails. Running out throws `InitOutcomeUnknownError`.
   */
  initDeadlineMs: number | null;
  /**
   * Observer of the gateway's startup phases (`onInitProgress()`): called
   * with one `InitProgress` per `meta/init_progress` line. `null` or absent
   * observes nothing.
   */
  initProgressHandler?: InitProgressHandler | null;
  /** The `meta/init` parameter `shutdown_in_flight_drain_ms`; `null` sends nothing. */
  shutdownInFlightDrainMs: number | null;
  modules: unknown[];
  persistentState: string | null;
  rosterProvider: RosterProvider | null;
  agentCustomizer: AgentCustomizer | null;
  topologyProvider: TopologyProvider | null;
  jobCredentialResolver: JobCredentialResolver | null;
  experimentalLiveConfig: ExperimentalLiveGatewayConfig | null;
  openaiLiveConfig: OpenAiLiveStdioConfig | null;
  consoleVoiceConfig?: ConsoleVoiceGatewayConfig | null;
}

function defaultConfig(): MetaBuilderConfig {
  return {
    mobConfigPath: null,
    preparedApplication: null,
    declareSpecUpdateExpectedRevision: null,
    sessionBuilder: null,
    errorCallback: null,
    eventLog: null,
    runtimeStore: null,
    consoleConfigPath: null,
    accessConfigPath: null,
    meerkatConfigPath: null,
    providerCredentialsRoot: null,
    sessionIdentityConfigRoot: null,
    nativeRealm: null,
    memberAuthBinding: null,
    httpListen: null,
    httpPublicBaseUrl: null,
    allowRemote: null,
    consoleRequireAppAuth: null,
    consoleReadOnly: null,
    consoleAllowedOrigins: null,
    consoleListNestedMobs: null,
    consoleMcp: null,
    consoleLogRetentionMs: null,
    consoleFetchTimeoutMs: null,
    demoLlm: false,
    memberCommsAddress: null,
    gatingConfigPath: null,
    routingConfigPath: null,
    hostRunnables: [],
    workgraphEnabled: null,
    forkInstructionPolicy: null,
    memberRestore: null,
    memoryConfig: null,
    agentMemoryConfig: null,
    authConfig: null,
    implicitDelegateIdleRetireSecs: undefined,
    maxSessions: null,
    gatewayTimeoutMs: null,
    gatewayBin: null,
    initDeadlineMs: null,
    initProgressHandler: null,
    shutdownInFlightDrainMs: null,
    modules: [],
    persistentState: null,
    rosterProvider: null,
    agentCustomizer: null,
    topologyProvider: null,
    jobCredentialResolver: null,
    experimentalLiveConfig: null,
    openaiLiveConfig: null,
    consoleVoiceConfig: null,
  };
}

// -- MetaBuilder --------------------------------------------------------

/**
 * Chainable builder for Meta runtime configuration.
 *
 * @example
 * ```ts
 * const rt = await Meta.builder()
 *   .mob("config/mob.toml")
 *   .gateway("./target/release/rpc_gateway")
 *   .build();
 * ```
 */
export class MetaBuilder {
  /** @internal */
  readonly _config: MetaBuilderConfig = defaultConfig();

  /**
   * The files `_applyConventionDefaults` applied: the config field each one
   * filled, its path, and what it configures.
   */
  private readonly _conventionApplied: Array<{
    option: "consoleConfigPath" | "accessConfigPath" | "gatingConfigPath" | "routingConfigPath";
    path: string;
    what: string;
  }> = [];

  mob(configPath: string): this {
    this._config.mobConfigPath = configPath;
    return this;
  }

  /**
   * Start from an authenticated prepared application instead of mob TOML.
   *
   * `bundle` is the prepared application's bytes exactly as prepared and
   * `digest` the digest declared for them. Both are transport only: the
   * gateway's native host composition authenticates them before any
   * definition, storage, identity or roster step, and refuses the start when
   * it cannot. Mutually exclusive with mob().
   */
  preparedApplication(bundle: Uint8Array, digest: string): this {
    if (!(bundle instanceof Uint8Array)) {
      throw new TypeError("preparedApplication bundle must be a Uint8Array");
    }
    if (typeof digest !== "string" || digest.length === 0) {
      throw new Error("preparedApplication digest must be a non-empty string");
    }
    this._config.preparedApplication = { bundle: Uint8Array.from(bundle), digest };
    return this;
  }

  /**
   * Apply this boot's mob definition as a one-shot revision-pinned update.
   *
   * The definition supplied by mob() or preparedApplication() is compared
   * and swapped against the canonical definition in persistentState().
   * `expectedRevision` must be the revision observed before constructing the
   * replacement definition. Exact replay converges; a stale revision or
   * different content at the successor revision raises the typed
   * `StorageResolutionError` during `build()`.
   *
   * Use this only on the activation that is authorized to change the
   * definition. Later ordinary restarts should omit the declaration.
   */
  declareSpecUpdate(expectedRevision: number): this {
    if (typeof expectedRevision !== "number" || !Number.isSafeInteger(expectedRevision)) {
      throw new TypeError("expectedRevision must be a non-negative integer");
    }
    if (expectedRevision < 0) {
      throw new RangeError("expectedRevision must be a non-negative integer");
    }
    this._config.declareSpecUpdateExpectedRevision = expectedRevision;
    return this;
  }

  /**
   * Register the session agent builder. A second argument (the session store
   * of earlier releases) is refused: nothing ever read it, and Core's own
   * session store holds every session.
   */
  sessionService(builder: SessionAgentBuilder, ...unsupported: never[]): this {
    if (unsupported.length > 0) {
      throw new TypeError(
        "sessionService() takes only a session builder; it accepts no session store",
      );
    }
    this._config.sessionBuilder = builder;
    return this;
  }

  /**
   * Configure the operational event log. Preferred form — a typed
   * declaration from the `eventLog` config module:
   *
   * ```ts
   * import { eventLog } from "@rkat/meta-sdk";
   * Meta.builder().eventLog(eventLog.memory({ batchSize: 64 }));
   * Meta.builder().eventLog(eventLog.memory({ maxEvents: 20_000 }));
   * Meta.builder().eventLog(eventLog.nullStore());
   * ```
   *
   * The gateway accepts only the declared ephemeral storage kinds
   * (`"memory"` — queryable in-process store; `"null"` — events
   * dropped) and rejects anything else at startup. Without this call no
   * events are ingested at all. The legacy raw form
   * `eventLog({ storage: ..., batch_size: ... })` keeps working.
   *
   * The memory store keeps its newest events within `maxEvents` events and
   * `maxBytes` bytes; a limit that is not named has the gateway's default,
   * and `unbounded: true` keeps every event. A launch that names one of the
   * three (in the raw form: `max_events`, `max_bytes`, `unbounded`) is
   * refused with `CapabilityUnavailableError`, once `meta/init` has settled,
   * by a gateway without the `event_log_retention` feature capability: such
   * a gateway would ignore the key and keep every event.
   */
  eventLog(
    options: { toDict(): Record<string, unknown> } | { storage: unknown; [key: string]: unknown },
  ): this {
    this._config.eventLog = "toDict" in options ? options : { ...options };
    return this;
  }

  /**
   * Declare the runtime store's durability explicitly. The gateway's
   * runtime store (session resume/archive/retire) is persistent SQLite by
   * default; a failed open is a startup error, not a silent in-memory
   * fallback. The only declarable alternative is the explicit in-memory
   * form:
   *
   * ```ts
   * import { runtimeStore } from "@rkat/meta-sdk";
   * Meta.builder().runtimeStore(runtimeStore.memory());
   * ```
   *
   * Sessions then do not survive gateway restart, and the choice shows up
   * in the storage census (`meta/status` → `storage.slots`). Accepts the
   * typed config or the raw wire dict `{ storage: "memory" }`.
   */
  runtimeStore(
    config: { toDict(): Record<string, unknown> } | { storage: unknown },
  ): this {
    this._config.runtimeStore = config;
    return this;
  }

  consoleConfig(configPath: string): this {
    this._config.consoleConfigPath = configPath;
    return this;
  }

  /**
   * Enable ABAC access control backed by an existing TOML file
   * (conventionally `config/access.toml`). The gateway reads and validates
   * the file at startup: a missing path, a directory, or an unreadable or
   * invalid file refuses initialization, and an explicit empty path is
   * rejected here. Name the first admin in the file; a configuration without
   * admins grants administration to nobody. Console admin edits persist back
   * to the same path. Without this, access control stays off only when
   * nothing is at `config/access.toml` (a missing or dangling parent directory
   * counts as nothing there). Any other entry there (even a directory or a
   * dangling `access.toml` link) and any lookup error other than ENOENT is
   * forwarded to the gateway's strict loader, which refuses initialization
   * when it cannot open, read, parse or validate the file. The loader does
   * not check the file type, so a FIFO there blocks startup instead of
   * refusing it.
   */
  accessControl(configPath: string): this {
    if (configPath === "") {
      throw new Error(
        "accessControl requires a non-empty path: since Meta 0.9.0 an empty path no " +
          "longer switches access control off. To keep access control off, do not call " +
          "accessControl(), and keep nothing at config/access.toml under the working " +
          "directory, which the builder loads when present",
      );
    }
    this._config.accessConfigPath = configPath;
    return this;
  }

  /**
   * Load a meerkat host `config.toml` into every agent the gateway builds.
   *
   * Emitted as `runtime_options.meerkat_config_path`. This is the only door
   * for the tables meerkat keeps in its host config rather than in
   * `mob.toml`: `[self_hosted]` (servers and model aliases) and `[realm]`
   * (backend, auth and binding profiles). A host-config `[models]` table
   * reaches the factory too, but a profile's `model` must be catalogued,
   * provider-annotated or defined under `mob.toml`'s own `[models.<id>]` to
   * pass the init model check. The gateway reads the file once at init and
   * refuses a missing, malformed or non-validating file (meerkat's
   * `Config::validate`); it also
   * refuses a `mob.toml` that carries `[self_hosted]` or `[realm]` at top
   * level, so a table in the wrong file is an error rather than a silent
   * drop. Opt-in: without this call the gateway builds from meerkat's default
   * config as before. Mirrors the Python builder's `meerkat_config(path)`.
   */
  meerkatConfig(configPath: string): this {
    if (!configPath.trim()) {
      throw new Error("meerkatConfig path must not be empty");
    }
    this._config.meerkatConfigPath = configPath;
    return this;
  }

  /**
   * Keep every agent's provider credentials under `rootPath`.
   *
   * Emitted as `runtime_options.provider_credentials_root`. `rootPath` is the
   * credentials directory itself, an absolute path: the gateway opens it once
   * at init (creating it when missing), and every agent it builds (members,
   * the agents they create, live sessions and the agent memory engines)
   * resolves and persists provider logins and tokens there instead of the
   * process default `<config dir>/meerkat/credentials`, which every process
   * of the OS user shares. A relative path, or a root the gateway cannot
   * open, refuses init; it never falls back to the default. Runtimes that
   * share a root share provider logins, so give each user their own, and pass
   * the same root on every reopen of that user's state. A host that kept
   * users apart with a per-process `XDG_CONFIG_HOME=<C>` passes
   * `<C>/meerkat/credentials` to keep their existing logins. Opt-in: without
   * this call the gateway keeps the process default as before. Mirrors the
   * Python builder's `provider_credentials_root(path)`.
   */
  providerCredentialsRoot(rootPath: string): this {
    if (!rootPath.trim()) {
      throw new Error("providerCredentialsRoot path must not be empty");
    }
    this._config.providerCredentialsRoot = rootPath;
    return this;
  }

  /**
   * Keep the members' comms key pairs under `rootPath`.
   *
   * Emitted as `runtime_options.session_identity_config_root`. A member on
   * in-process comms has a key pair of its own, one directory per session.
   * With this root the gateway keeps them under
   * `<rootPath>/.rkat/session_comms_identity` and looks nowhere else. Without
   * it they are under the per-user default of the account that runs the
   * gateway: `$XDG_STATE_HOME/meerkat/session_comms_identity` (else
   * `~/.local/state/meerkat/session_comms_identity`) on Linux,
   * `~/Library/Application Support/meerkat/session_comms_identity` on macOS.
   *
   * A restored member's comms endpoint must match the one its state recorded,
   * so a start that does not find the key pairs brings every restored member
   * up broken. Keep the root on storage that survives a restart and moves
   * with the state directory, and pass the same root on every reopen: a start
   * on another host with that state and that root then recovers as a restart
   * on the same host does. Turning the root on, or changing it, for members
   * whose key pairs are elsewhere marks each of them broken at the next
   * start: copy their per-session directories into
   * `<rootPath>/.rkat/session_comms_identity` first.
   *
   * The same root is the user-global convention root of the agents the
   * gateway builds, which Meerkat consults when it resolves skill
   * repositories. Pass an absolute path: the gateway takes the path as it is
   * given and does not check that the directory exists. A relative path is
   * not refused: it resolves against the working directory of the gateway
   * process, which is this host's own when the SDK starts the gateway, so a
   * host started from another directory looks for the key pairs in another
   * place. Opt-in: without this call the gateway keeps the per-user default
   * as before. Mirrors the Python builder's
   * `session_identity_config_root(path)` and the Rust builder's
   * `session_identity_config_root`.
   */
  sessionIdentityConfigRoot(rootPath: string): this {
    if (!rootPath.trim()) {
      throw new Error("sessionIdentityConfigRoot path must not be empty");
    }
    this._config.sessionIdentityConfigRoot = rootPath;
    return this;
  }

  /**
   * Build every agent from a native realm's effective configuration.
   *
   * Emitted as `runtime_options.native_realm`. `realm.realmId` names a realm
   * a native host keeps under `realm.stateRoot`, the realms root it lives
   * under; `realm.userConfigRoot` is the home-like root whose
   * `.rkat/config.toml` is the `global` realm's document, and
   * `realm.contextRoot` the native host's context root. Each root is an
   * absolute path. The gateway reads the realm's whole configuration once at
   * init with Meerkat's own native reader, copying and writing nothing, and
   * every agent it builds starts from it in place of a host config file: this
   * and `meerkatConfig` are refused together. A realm the state root does not
   * hold, or a configuration that cannot be read or does not validate,
   * refuses init; it never falls back to the default configuration.
   * Requires `memberAuthBinding`, the binding the members build with.
   * Opt-in: without this call nothing is sent. Mirrors the Python builder's
   * `native_realm(realm_id, *, context_root, state_root, user_config_root)`.
   */
  nativeRealm(realm: NativeRealm): this {
    this._config.nativeRealm = validateNativeRealm(realm);
    return this;
  }

  /**
   * Build every member with `binding`.
   *
   * Emitted as `runtime_options.member_auth_binding`: a configured binding of
   * the members' configuration (a `nativeRealm`'s, or the `meerkatConfig`
   * file's). Its `origin`, when set, is `"configured"`. At init the gateway
   * refuses a binding the configuration does not define, a definition profile
   * whose model or provider the binding does not serve, and anything that
   * would make provider calls off the binding: an automatic spawn policy, a
   * model fallback target off the binding, image generation, or the agent
   * memory engines, in the definition, a realm profile it references or a
   * stored child mob, and an identity declaration an earlier launch adopted
   * that was sealed with no binding or another one. Every member it builds
   * then uses exactly this binding, or its build is refused: roster members,
   * helpers and forks, later spawns and `spawn_member` members, respawns and
   * resets, members rebuilt on their sessions after a restart, and the
   * members of child mobs. A member Meerkat rebuilds from its own records (a
   * fork seated before the launch named the binding) keeps the binding its
   * session recorded, so one recorded off this binding is refused at its
   * rebuild and must be re-created. A spawn that names another binding is
   * refused, as are identity declaration changes, an attach of a session
   * whose live actor runs another binding, and a child mob that would make
   * provider calls off the binding. It never falls back to a default
   * binding. A running gateway never changes it: a new binding takes effect
   * in a new launch. Opt-in: without this call nothing is sent and the
   * members keep Meerkat's default binding selection. Mirrors the Python
   * builder's `member_auth_binding(binding)`.
   */
  memberAuthBinding(binding: AuthBindingRef): this {
    this._config.memberAuthBinding = validateAuthBindingRef(binding);
    return this;
  }

  /**
   * Install the public OpenAI Live stdio registration
   * (`runtime_options.openai_live`).
   *
   * The gateway remains disabled when omitted. The selected binary must be
   * compiled with `openai-live`. Mutually exclusive with `experimentalLive`.
   */
  openaiLive(config: OpenAiLiveStdioConfig): this {
    this._config.openaiLiveConfig = config;
    return this;
  }

  /**
   * Register authenticated console voice (`runtime_options.console_voice`).
   * Requires persistent sessions, console auth, and an `openai-live` gateway.
   * The principal must match the authenticated console subject.
   * Set `instantConnect` to `true` for signed webhook startup or
   * `"automatic"` for webhook-free startup. The default is off.
   */
  consoleVoice(config: ConsoleVoiceGatewayConfig): this {
    this._config.consoleVoiceConfig = config;
    return this;
  }

  /**
   * DEPRECATED: install the explicit pre-release GPT Live stdio registration
   * (private ChatGPT-brokered path). Prefer {@link openaiLive}.
   *
   * The gateway remains disabled when omitted. The selected binary must be
   * compiled with `experimental-gpt-live` and matching Gate0 evidence.
   */
  experimentalLive(config: ExperimentalLiveGatewayConfig): this {
    this._config.experimentalLiveConfig = config;
    return this;
  }

  consoleAuthRequired(required: boolean): this {
    this._config.consoleRequireAppAuth = required;
    return this;
  }

  consoleReadOnly(readOnly = true): this {
    this._config.consoleReadOnly = readOnly;
    return this;
  }

  /**
   * List the origins whose pages this gateway's console answers.
   *
   * Emitted as `runtime_options.console_allowed_origins`. A browser page of
   * a listed origin (another gateway's console that lists this gateway, for
   * one) may ask this console's routes with the credentials the browser
   * holds for this gateway. Listing an origin lets that origin's pages act
   * at this gateway as whoever is signed in here, within its rules: the
   * caller is whoever those credentials name here, and this gateway's
   * access rules decide every read and every write. The answer is given
   * only while access control is on; while it is off a request from a
   * listed origin is refused (403 `remote_reach_refused`, reason
   * `access_control_off`).
   *
   * Each origin is an `http` or `https` origin (scheme, host, optional
   * port) with no path, at most 32 of them. The gateway is the one parser:
   * this setter passes the strings on as they are, and the gateway refuses
   * the launch for a value outside the form. Without this call, or with an
   * empty list, nothing is sent and no origin is listed. A gateway older
   * than the option refuses the launch as an unsupported runtime option.
   * Mirrors the Python builder's `console_allowed_origins`.
   */
  consoleAllowedOrigins(origins: readonly string[]): this {
    if (!Array.isArray(origins)) {
      throw new Error("consoleAllowedOrigins must be a list of origin strings");
    }
    if (origins.some((origin) => typeof origin !== "string" || !origin)) {
      throw new Error("consoleAllowedOrigins must hold non-empty origin strings");
    }
    this._config.consoleAllowedOrigins = [...origins];
    return this;
  }

  /**
   * Set whether the console lists the mobs nested under the gateway's mob.
   *
   * Emitted as `runtime_options.console_list_nested_mobs`. The gateway
   * default lists them: the mobs a member of that mob created, and the mobs
   * made under those at any depth, with their members, to the callers the
   * access rules allow. Pass `false` to hide every nested mob and its
   * members on every console read, as releases before the listing did.
   */
  consoleListNestedMobs(listed: boolean): this {
    this._config.consoleListNestedMobs = listed;
    return this;
  }

  /**
   * Serve the Console's MCP door, `POST /console/mcp`.
   *
   * Emitted as `runtime_options.console_mcp`. The gateway default serves no
   * such path. With the option on, the gateway checks the caller's
   * Console access and the credential's permissions. Since Meta 0.9.26,
   * a named personal token with the Decide approvals permission can let
   * a client decide approvals as the signed-in user. Existing credentials
   * keep their original tools.
   *
   * The gateway then names
   * `"console_mcp"` among its feature capabilities (`supportsConsoleMcp`),
   * and `MetaRuntime.consoleMcpUrl` is the door's address. A gateway older
   * than the option refuses the launch as an unsupported runtime option.
   */
  consoleMcp(enabled = true): this {
    this._config.consoleMcp = enabled;
    return this;
  }

  /**
   * Declare how long the console log keeps the frames retention removes.
   *
   * Emitted as `runtime_options.console_log = { retention_ms }`, a whole
   * number of milliseconds, at least 3600000 (one hour). The gateway then
   * removes, at its start and every hour, the console log's frames older
   * than that from the old end of the log, and keeps the frames a person
   * looks back for however old they are: send records, private replies,
   * agent lifecycle records, app locators and the record of each removal.
   * Without this call nothing is sent and the console log keeps every
   * frame. A gateway older than the option refuses the launch as an
   * unsupported runtime option.
   */
  consoleLog(options: { retentionMs: number }): this {
    const retentionMs = options?.retentionMs;
    if (typeof retentionMs !== "number" || !Number.isSafeInteger(retentionMs)) {
      throw new Error(
        "consoleLog retentionMs must be a whole number of milliseconds",
      );
    }
    if (retentionMs < CONSOLE_LOG_MIN_RETENTION_MS) {
      throw new Error(
        `consoleLog retentionMs must be at least ${CONSOLE_LOG_MIN_RETENTION_MS} (one hour)`,
      );
    }
    this._config.consoleLogRetentionMs = retentionMs;
    return this;
  }

  /**
   * Bind the gateway HTTP listener to `HOST:PORT`.
   *
   * Emitted as `runtime_options.http_listen`. The default is `127.0.0.1:0`:
   * loopback, ephemeral port, the only bind every earlier release had. A
   * non-loopback address (`0.0.0.0:8080`) is refused at init unless the
   * console enforces app auth (`auth(...)`) or the launch acknowledges the
   * exposure with `allowRemote()`; the gateway logs a WARN line for every
   * non-loopback bind. IP literals only, no hostnames. The init result's
   * `http_base_url` keeps the same-host form (`127.0.0.1` for a wildcard
   * bind). Mirrors the Python builder's `http_listen`.
   */
  httpListen(listen: string): this {
    if (!listen.trim()) {
      throw new Error("httpListen address must not be empty");
    }
    this._config.httpListen = listen.trim();
    return this;
  }

  /**
   * Advertise the base URL clients reach the gateway at through a proxy.
   *
   * Emitted as `runtime_options.http_public_base_url` and reported back in
   * the init result; the gateway never binds it. Read it after `connect()`
   * as `runtime.rustHttpPublicBaseUrl`. Mirrors the Python builder's
   * `http_public_base_url`.
   */
  httpPublicBaseUrl(url: string): this {
    if (!url.trim()) {
      throw new Error("httpPublicBaseUrl must not be empty");
    }
    this._config.httpPublicBaseUrl = url.trim();
    return this;
  }

  /**
   * Acknowledge that `httpListen` exposes the listener beyond this host.
   *
   * Emitted as `runtime_options.allow_remote`. Same word and rule as
   * `--allow-remote` on `rkat-rpc --tcp`: an exposure acknowledgement, not an
   * auth mechanism. Without app auth the console treats every caller as one
   * anonymous caller, even behind a proxy that signs people in; configure
   * `auth_config` to tell people apart. Mirrors the Python builder's
   * `allow_remote`.
   */
  allowRemote(allow = true): this {
    this._config.allowRemote = allow;
    return this;
  }

  /**
   * Let in-flight member turns finish on a graceful stop, for up to
   * `windowMs`.
   *
   * Emitted as the `meta/init` parameter `shutdown_in_flight_drain_ms`. On
   * this SDK's shutdown handshake or a SIGTERM, the gateway stops the mob with
   * its members' current runs left running and waits for them, up to the
   * window, before it shuts down. A turn still running at the bound is
   * settled by the shutdown, as without a drain: a durable member's turn and
   * its eligible queued input are kept for the member's next start, and any
   * other turn is cancelled. The gateway's advertised shutdown horizon grows
   * by the window plus 10 seconds for the drain's own Stop, and this
   * transport waits that much longer on close. 0 (the default) drains
   * nothing; the most is 300000 (5 minutes). Mirrors the Python builder's
   * `shutdown_in_flight_drain_ms`.
   */
  shutdownInFlightDrainMs(windowMs: number): this {
    if (!Number.isInteger(windowMs) || windowMs < 0 || windowMs > 300_000) {
      throw new Error(
        "shutdownInFlightDrainMs must be an integer of milliseconds in 0..=300000",
      );
    }
    this._config.shutdownInFlightDrainMs = windowMs;
    return this;
  }

  consoleFetchTimeoutMs(timeoutMs: number): this {
    if (!Number.isInteger(timeoutMs) || timeoutMs <= 0) {
      throw new Error("consoleFetchTimeoutMs must be a positive integer");
    }
    this._config.consoleFetchTimeoutMs = timeoutMs;
    return this;
  }

  /**
   * Use the gateway's deterministic in-process LLM client.
   *
   * This is intended for local demos, smoke tests, and examples that need
   * autonomous agents to stay live without requiring provider credentials.
   */
  demoLlm(enabled = true): this {
    this._config.demoLlm = enabled;
    return this;
  }

  /**
   * Give the gateway's member a signed TCP comms endpoint.
   *
   * External members run in another process and cannot reply to the default
   * in-process endpoints. A gateway with this option serves one member: the
   * first member built holds the place until it is retired, and every other
   * member is refused before it is built (see `member_comms_address` in the
   * configuration reference). The default address binds a kernel-picked
   * loopback port. Pass a concrete externally reachable interface address
   * for cross-host peers.
   *
   * The default address (port `0`) is for a mob that does not outlive its
   * process: on persistent state a restarted member binds another port, is
   * restored broken, and its wires to members of other gateways are dead
   * (`MobHandle.wireCrossMob` says how to wire them again). Give a mob with
   * persistent state a fixed address, a port of your choice.
   */
  memberCommsTcp(address = "127.0.0.1:0"): this {
    if (!address.trim()) {
      throw new Error("memberCommsTcp address must not be empty");
    }
    this._config.memberCommsAddress = address;
    return this;
  }

  onError(callback: ErrorCallback): this {
    this._config.errorCallback = callback;
    return this;
  }

  /**
   * Load gating tiers and escalation from an existing config file
   * (conventionally `config/gating.toml`). The gateway reads and validates
   * the file at startup: a missing path, a directory, or an unreadable or
   * invalid file refuses initialization, and an explicit empty path is
   * rejected here. Without this, gating stays off only when nothing is at
   * `config/gating.toml` (a missing or dangling parent directory counts as
   * nothing there). Any other entry there (even a directory or a dangling
   * `gating.toml` link) and any lookup error other than ENOENT is forwarded
   * to the gateway's strict loader, which refuses initialization when it
   * cannot open or read the file or rejects its contents. The loader does
   * not check the file type, so a FIFO there blocks startup instead of
   * refusing it.
   */
  gating(configPath: string): this {
    if (configPath === "") {
      throw new Error(
        "gating requires a non-empty path: since Meta 0.9.0 an empty path no longer " +
          "switches gating off. To keep gating off, do not call gating(), and keep nothing " +
          "at config/gating.toml under the working directory, which the builder loads " +
          "when present",
      );
    }
    this._config.gatingConfigPath = configPath;
    return this;
  }

  routing(configPath: string): this {
    this._config.routingConfigPath = configPath;
    return this;
  }

  /**
   * Declare deterministic (non-LLM) schedule targets, replacing the list.
   * Sent as `runtime_options.host_runnables`. A durable schedule targeting
   * `{target_kind: "host_runnable", runnable: "name"}` calls the handler
   * registered with `onScheduleFire`. Requires a persistent
   * gateway with its schedule host running. The gateway validates duplicate
   * and reserved names.
   */
  hostRunnables(names: readonly string[]): this {
    const declared = [...names];
    for (const name of declared) {
      if (typeof name !== "string" || !name.trim()) {
        throw new TypeError("host runnable names must be non-empty strings");
      }
    }
    this._config.hostRunnables = declared;
    return this;
  }

  /**
   * Register or replace a host-local schedule handler before `build()`
   * connects. Each runtime gets its own handler map; later registrations on
   * this builder do not change an existing runtime. Declare gateway targets
   * separately with `hostRunnables`, in either order before `build()`, which
   * refuses handlers for undeclared names before starting the gateway.
   * Use this when stored schedules may fire
   * during startup; `MetaRuntime.onScheduleFire` can replace a handler later.
   */
  onScheduleFire(name: string, handler: ScheduleFireHandler): this {
    if (typeof name !== "string" || !name.trim()) {
      throw new TypeError("runnable name must be a non-empty string");
    }
    if (typeof handler !== "function") {
      throw new TypeError("handler must be callable");
    }
    const handlers = new Map(this._config.scheduleFireHandlers);
    handlers.set(name, handler);
    this._config.scheduleFireHandlers = handlers;
    return this;
  }

  /**
   * Enable or disable WorkGraph service construction (goals, work items,
   * attention bindings). Defaults to enabled on the gateway; pass `false`
   * to opt out of construction entirely.
   */
  /**
   * Enable/disable WorkGraph, or pass a string DIRECTORY for an explicit
   * durable store location (`workgraph.sqlite3` created inside) — for
   * launches without a state dir that would otherwise be memory-backed.
   */
  workgraph(enabled: boolean | string = true): this {
    this._config.workgraphEnabled = enabled;
    return this;
  }

  /**
   * Enable mob announcements (`runtime_options.mob_announcements`). `true`
   * sends `{enabled: true}` and `false` sends `{enabled: false}`. An object
   * is sent unchanged, in wire form, for the batch, retention and limit
   * options (`{enabled: true, batch: {...}, retention_ms: ...}`; see the
   * configuration reference). The gateway enables them only on a
   * persistent, identity-first launch, and refuses the init otherwise.
   * Omitted entirely when never called.
   */
  mobAnnouncements(config: Readonly<Record<string, unknown>> | boolean = true): this {
    this._config.mobAnnouncements =
      typeof config === "boolean" ? { enabled: config } : { ...config };
    return this;
  }

  /**
   * Set what a fork of a member with activated host instructions does
   * (`runtime_options.fork_instruction_policy`): `"require_explicit_activation"`
   * (the gateway default when unset), `"reactivate_inherited"` or `"refuse"`.
   */
  forkInstructionPolicy(policy: ForkInstructionPolicy): this {
    if (
      policy !== "require_explicit_activation" &&
      policy !== "reactivate_inherited" &&
      policy !== "refuse"
    ) {
      throw new RangeError(
        "forkInstructionPolicy must be 'require_explicit_activation', 'reactivate_inherited' or 'refuse'",
      );
    }
    this._config.forkInstructionPolicy = policy;
    return this;
  }

  /**
   * Launch with the host's policy for changes of long-term agents
   * (`runtime_options.identity_creation`), sent unchanged, in wire form: the
   * gateway owns the policy's shape and refuses the init for one it cannot
   * read. Without a policy, and with one whose `enabled` is false, every
   * change of `runtime.identities` is refused `change_denied`. A rule
   * selects by the change, the requester and the target, and gives an
   * outcome; this SDK's calls are the host on the `rpc` surface:
   *
   * ```ts
   * Meta.builder().identityCreation({
   *   enabled: true,
   *   approval: { rules: [{
   *     change: ["adopt"],
   *     requester: { kind: "host", surface: "rpc" },
   *     outcome: { kind: "allow" },
   *   }] },
   * });
   * ```
   *
   * The optional `model_choices` policy member maps profile names to arrays
   * of explicit model IDs. An absent or empty map permits only inheritance.
   * Listing IDs does not grant permission to create agents.
   *
   * The outcomes of this release are `allow`, `require_approval` (with an
   * `approver`) and `deny`; a policy that names `notify` or `review` is
   * refused at init. The policy needs a persistent launch
   * (`persistentState`). Omitted entirely when never called.
   */
  identityCreation(policy: Readonly<Record<string, unknown>>): this {
    if (typeof policy !== "object" || policy === null || Array.isArray(policy)) {
      throw new TypeError("identityCreation takes the policy as an object");
    }
    this._config.identityCreation = structuredClone(policy) as Record<string, unknown>;
    return this;
  }

  /**
   * Declare the decision ingresses the host attests people through
   * (`runtime_options.decisions`). The gateway refuses the init when an
   * entry is malformed, or when the access configuration's approver map
   * names an ingress not declared here.
   */
  decisionIngresses(ingresses: readonly DecisionIngressDeclaration[]): this {
    this._config.decisionIngresses = ingresses.map((entry) => ({ ...entry }));
    return this;
  }

  /**
   * Set how the mob materializes its seated members when it starts
   * (`runtime_options.member_restore`): `"on_demand"` (the gateway default
   * when unset: only the members that hold work are materialized at start,
   * every other member on its first delivery), `"on_demand_verified"` (as
   * `"on_demand"`, plus one read-only check of every other member before
   * ready, so a member whose session cannot be resumed reads broken at
   * ready) or `"eager"` (every member is materialized at start). Under every
   * value each roster identity is a member of the mob, listed, addressable
   * and reported active from ready, and a read never materializes a member.
   * A gateway older than this option refuses it as an unsupported runtime
   * option.
   */
  memberRestore(restore: MemberRestore): this {
    if (restore !== "on_demand" && restore !== "on_demand_verified" && restore !== "eager") {
      throw new RangeError("memberRestore must be 'on_demand', 'on_demand_verified' or 'eager'");
    }
    this._config.memberRestore = restore;
    return this;
  }

  memory(config?: unknown, options?: { stores?: string[] }): this {
    if (config === undefined && options?.stores !== undefined) {
      throw new Error(
        "memory(stores=...) is not supported by the Rust gateway; pass memory.localJson()",
      );
    }
    this._config.memoryConfig = config ?? null;
    return this;
  }

  agentMemory(
    config: true | {
      enabled?: boolean;
      realm?: string;
      selection?: "always" | "contextual";
      maxEntries?: number;
      recallTimeoutMs?: number;
      recallFailurePolicy?: "skip" | "fail";
      instructionHeader?: string;
      perTurnInjection?: "off" | "budgeted";
      defangInbound?: boolean;
      /**
       * `"markdown"` is deliberately absent: it is retired as a live store and
       * the gateway now refuses it at init (-32014). A compile error here beats
       * a boot failure. Existing markdown files still migrate - point the
       * default sqlite store at the same agent-memory directory and it imports
       * them on first open.
       */
      store?: "sqlite";
      llmWrites?: "observed" | "quarantined";
      recorderTool?: boolean;
      contentTrust?: {
        trustedMcpServers?: string[];
        untrustedTools?: string[];
        trustedTools?: string[];
      };
      /**
       * RETIRED, and narrowed to the one value that still means anything.
       * The §8.3 LLM recall-selector stage was removed unactivated, so recall
       * is the deterministic lexical path on every turn. The gateway accepts
       * absent or `"off"` for migration compatibility and refuses every
       * activation-shaped value at init.
       */
      selector?: "off";
      operatorScope?: "off" | "provisional";
      /**
       * Distinct profile names of the launch mob. An agent of a listed
       * profile, an agent it created (and so on up the agents that created
       * each other), and an agent whose profile its own mob does not define,
       * is listed the records of its own memory only in the memory index of
       * its build: none of its mob's shared records and none of the realm's.
       * A filter on what an agent is listed, not a boundary between tenants;
       * it takes effect at an agent's next new session. The gateway refuses
       * the start when a listed name is no profile of the launch mob.
       */
      ownMemoryOnlyProfiles?: string[];
      distiller?: boolean | {
        enabled?: boolean;
        /**
         * What belongs in agent memory in this deployment and what belongs
         * in another system the deployment has (an order system, a wiki, a
         * ticket tracker): the last section of the stage's prompt. At most
         * 4096 bytes of UTF-8; the gateway refuses a longer one whole at
         * init, and an empty one. A stage without it sends the prompt it
         * always sent. A run under guidance names it by a `sha256:` version
         * of the text.
         */
        guidance?: string;
        runsPerHour?: number;
        minInteractions?: number;
        /** Output-token ceiling for the distill call. Unset keeps the profile default. */
        maxOutputTokens?: number;
        model?: string;
      };
      steward?: boolean | {
        enabled?: boolean;
        cadence?: string;
        /**
         * As the distiller's `guidance`: the last section of the two prompts
         * of a dream that decide what memory keeps.
         */
        guidance?: string;
        model?: string;
        perMob?: boolean;
        runsPerDay?: number;
        minSignals?: number;
        /** Output-token ceiling for the dream call. Unset keeps the profile default. */
        maxOutputTokens?: number;
        /**
         * Where the steward may write. `"all"` (the default) is no limit.
         * `"identity"`: it changes nothing in a mob or realm scope.
         * `"own_identity"`: as `"identity"`, and a create or supersede must
         * name source records that are all in the scope it writes. Not a
         * privacy boundary between identities: one dream still reads the
         * records of every identity it covers.
         */
        writeScopes?: "all" | "identity" | "own_identity";
        /**
         * Who decides the steward's promotion gates and how long one stays
         * open. `requestedApprover` is the approver id the gate names: only
         * a decision made as that approver is accepted. `approvalTimeoutMs`
         * is the gate's window, from 1000 to 604800000 (seven days); a gate
         * nobody decides in time expires and commits nothing. Each is
         * optional: without one the gate names no approver, or stays open
         * for the gating default of sixty seconds, as before.
         */
        promotionGate?: {
          requestedApprover?: string;
          approvalTimeoutMs?: number;
        };
      };
      /**
       * PARKED. Only disabled compatibility forms are accepted. The internal
       * Rust engine remains available for validation, but the public gateway
       * has no supported activation seam or provider proof in this release.
       */
      hygienist?: false | {
        enabled: false;
        runsPerDay?: number;
        model?: string;
        maxOutputTokens?: number;
      };
    } = true,
  ): this {
    // Runtime unknown-key rejection for plain-JS callers (the type already
    // catches typos for TS callers): a typo'd option would otherwise be
    // silently dropped here, before the gateway's own fail-loud check.
    if (config !== true) {
      rejectUnknownKeys(config, AGENT_MEMORY_KEYS, "agentMemory");
    }
    if (config !== true && config.enabled === false) {
      this._config.agentMemoryConfig = { enabled: false };
      return this;
    }
    if (config === true) {
      this._config.agentMemoryConfig = true;
      return this;
    }
    const wire: Record<string, unknown> = {};
    if (config.enabled !== undefined) wire.enabled = config.enabled;
    if (config.realm !== undefined) wire.realm = config.realm;
    if (config.selection !== undefined) wire.selection = config.selection;
    if (config.maxEntries !== undefined) wire.max_entries = config.maxEntries;
    if (config.recallTimeoutMs !== undefined) {
      wire.recall_timeout_ms = config.recallTimeoutMs;
    }
    if (config.recallFailurePolicy !== undefined) {
      wire.recall_failure_policy = config.recallFailurePolicy;
    }
    if (config.instructionHeader !== undefined) {
      wire.instruction_header = config.instructionHeader;
    }
    if (config.perTurnInjection !== undefined) {
      wire.per_turn_injection = config.perTurnInjection;
    }
    if (config.defangInbound !== undefined) {
      wire.defang_inbound = config.defangInbound;
    }
    if (config.store !== undefined) wire.store = config.store;
    if (config.llmWrites !== undefined) wire.llm_writes = config.llmWrites;
    if (config.recorderTool !== undefined) {
      wire.recorder_tool = config.recorderTool;
    }
    if (config.contentTrust !== undefined) {
      rejectUnknownKeys(
        config.contentTrust,
        CONTENT_TRUST_KEYS,
        "agentMemory contentTrust",
      );
      const contentTrust: Record<string, unknown> = {};
      if (config.contentTrust.trustedMcpServers !== undefined) {
        contentTrust.trusted_mcp_servers = config.contentTrust.trustedMcpServers;
      }
      if (config.contentTrust.untrustedTools !== undefined) {
        contentTrust.untrusted_tools = config.contentTrust.untrustedTools;
      }
      if (config.contentTrust.trustedTools !== undefined) {
        contentTrust.trusted_tools = config.contentTrust.trustedTools;
      }
      wire.content_trust = contentTrust;
    }
    if (config.selector !== undefined) {
      if (config.selector !== "off") {
        throw new Error(
          "agentMemory selector is RETIRED; remove it or set selector to 'off'",
        );
      }
      wire.selector = config.selector;
    }
    if (config.operatorScope !== undefined) {
      wire.operator_scope = config.operatorScope;
    }
    if (config.ownMemoryOnlyProfiles !== undefined) {
      // Forwarded as given: the gateway checks the names against the launch
      // mob's definition and refuses the start on one it lacks.
      wire.own_memory_only_profiles = [...config.ownMemoryOnlyProfiles];
    }
    if (config.distiller !== undefined) {
      if (typeof config.distiller === "boolean") {
        wire.distiller = config.distiller;
      } else {
        rejectUnknownKeys(
          config.distiller,
          DISTILLER_KEYS,
          "agentMemory distiller",
        );
        const distiller: Record<string, unknown> = {};
        if (config.distiller.enabled !== undefined) {
          distiller.enabled = config.distiller.enabled;
        }
        if (config.distiller.guidance !== undefined) {
          // Forwarded as given: the gateway validates it.
          distiller.guidance = config.distiller.guidance;
        }
        if (config.distiller.runsPerHour !== undefined) {
          distiller.runs_per_hour = config.distiller.runsPerHour;
        }
        if (config.distiller.minInteractions !== undefined) {
          distiller.min_interactions = config.distiller.minInteractions;
        }
        const distillerCeiling = stageMaxOutputTokens(
          config.distiller,
          "agentMemory distiller",
        );
        if (distillerCeiling !== undefined) {
          distiller.max_output_tokens = distillerCeiling;
        }
        if (config.distiller.model !== undefined) {
          distiller.model = config.distiller.model;
        }
        wire.distiller = distiller;
      }
    }
    if (config.steward !== undefined) {
      if (typeof config.steward === "boolean") {
        wire.steward = config.steward;
      } else {
        rejectUnknownKeys(config.steward, STEWARD_KEYS, "agentMemory steward");
        const steward: Record<string, unknown> = {};
        if (config.steward.enabled !== undefined) {
          steward.enabled = config.steward.enabled;
        }
        if (config.steward.cadence !== undefined) {
          steward.cadence = config.steward.cadence;
        }
        if (config.steward.guidance !== undefined) {
          steward.guidance = config.steward.guidance;
        }
        if (config.steward.model !== undefined) {
          steward.model = config.steward.model;
        }
        if (config.steward.perMob !== undefined) {
          steward.per_mob = config.steward.perMob;
        }
        // Either spelling is forwarded: a spelling that passes the check
        // above and is then left out would be dropped without a word.
        const stewardCeiling = stageMaxOutputTokens(
          config.steward,
          "agentMemory steward",
        );
        if (stewardCeiling !== undefined) {
          steward.max_output_tokens = stewardCeiling;
        }
        if (config.steward.runsPerDay !== undefined) {
          steward.runs_per_day = config.steward.runsPerDay;
        }
        if (config.steward.minSignals !== undefined) {
          steward.min_signals = config.steward.minSignals;
        }
        if (config.steward.writeScopes !== undefined) {
          steward.write_scopes = config.steward.writeScopes;
        }
        if (config.steward.promotionGate !== undefined) {
          const gate: unknown = config.steward.promotionGate;
          if (gate === null || typeof gate !== "object" || Array.isArray(gate)) {
            // A gate that is no object is sent as given: the gateway
            // refuses it at init, as it refuses every value of this option
            // it cannot honour.
            steward.promotion_gate = gate;
          } else {
            rejectUnknownKeys(
              gate,
              PROMOTION_GATE_KEYS,
              "agentMemory steward promotionGate",
            );
            const given = gate as {
              requestedApprover?: unknown;
              approvalTimeoutMs?: unknown;
            };
            const promotionGate: Record<string, unknown> = {};
            if (given.requestedApprover !== undefined) {
              promotionGate.requested_approver = given.requestedApprover;
            }
            if (given.approvalTimeoutMs !== undefined) {
              promotionGate.approval_timeout_ms = given.approvalTimeoutMs;
            }
            steward.promotion_gate = promotionGate;
          }
        }
        wire.steward = steward;
      }
    }
    if (config.hygienist !== undefined) {
      if (
        config.hygienist !== false &&
        (typeof config.hygienist !== "object" ||
          config.hygienist.enabled !== false)
      ) {
        throw new Error(
          "agentMemory hygienist is PARKED and cannot be enabled; remove it, use false, or use { enabled: false }",
        );
      }
      if (typeof config.hygienist === "boolean") {
        wire.hygienist = config.hygienist;
      } else {
        rejectUnknownKeys(
          config.hygienist,
          HYGIENIST_KEYS,
          "agentMemory hygienist",
        );
        const hygienist: Record<string, unknown> = {};
        if (config.hygienist.enabled !== undefined) {
          hygienist.enabled = config.hygienist.enabled;
        }
        if (config.hygienist.runsPerDay !== undefined) {
          hygienist.runs_per_day = config.hygienist.runsPerDay;
        }
        if (config.hygienist.model !== undefined) {
          hygienist.model = config.hygienist.model;
        }
        const hygienistCeiling = stageMaxOutputTokens(
          config.hygienist,
          "agentMemory hygienist",
        );
        if (hygienistCeiling !== undefined) {
          hygienist.max_output_tokens = hygienistCeiling;
        }
        wire.hygienist = hygienist;
      }
    }
    this._config.agentMemoryConfig = wire;
    return this;
  }

  auth(config: unknown): this {
    this._config.authConfig = config;
    return this;
  }

  implicitDelegateIdleRetirement(seconds: number | null): this {
    if (seconds !== null && (!Number.isFinite(seconds) || seconds < 0)) {
      throw new Error(
        "implicit delegate idle retirement seconds must be non-negative or null",
      );
    }
    this._config.implicitDelegateIdleRetireSecs = seconds;
    return this;
  }

  /**
   * Name the artifacts this host installed (extension packages, plugins).
   *
   * Emitted as `runtime_options.installed_artifacts` at the trusted
   * bootstrap. With a set, every callback tool must name a
   * {@link ToolArtifactRef} from it (`registerTool(..., { artifact })`) whose
   * digest matches; an unknown, mismatched or missing reference refuses the
   * build before any tool is published. Without a set, callback tools stay
   * unassociated. Attribution only, never authority.
   */
  installedArtifacts(artifacts: Iterable<ToolArtifactRef>): this {
    const list = [...artifacts].map(validateToolArtifactRef);
    const seen = new Map<string, string>();
    for (const artifact of list) {
      const digest = seen.get(artifact.artifactId);
      if (digest !== undefined && digest !== artifact.digest) {
        throw new Error(
          `installed artifact ${artifact.artifactId} is listed with two different digests`,
        );
      }
      seen.set(artifact.artifactId, artifact.digest);
    }
    this._config.installedArtifacts = list;
    return this;
  }

  maxSessions(maxSessions: number): this {
    if (!Number.isInteger(maxSessions) || maxSessions <= 0) {
      throw new Error("maxSessions must be a positive integer");
    }
    this._config.maxSessions = maxSessions;
    return this;
  }

  gatewayTimeoutMs(timeoutMs: number): this {
    if (!Number.isInteger(timeoutMs) || timeoutMs <= 0) {
      throw new Error("gatewayTimeoutMs must be a positive integer");
    }
    this._config.gatewayTimeoutMs = timeoutMs;
    return this;
  }

  gateway(binPath: string): this {
    this._config.gatewayBin = binPath;
    return this;
  }

  /**
   * Compose the local gateway process. Every `connect()` calls `factory`
   * with the `gateway()` binary to build the transport it starts, in place
   * of the default `PersistentTransport`, so a host can pass extra arguments,
   * stdio slots or its own startup step. Host-local only: nothing about it is
   * sent in RPC. `shutdown()` and a failed connect stop the returned
   * transport. Requires `gateway()`.
   */
  gatewayTransport(factory: GatewayTransportFactory): this {
    if (typeof factory !== "function") {
      throw new TypeError("gateway transport factory must be callable");
    }
    this._config.gatewayTransportFactory = factory;
    return this;
  }

  /**
   * Cap how long `connect()` waits for an accepted `meta/init`.
   *
   * A gateway that accepted init keeps working through its startup phases
   * (provider callbacks, restore, prewarm) and then settles ready or failed.
   * By default the SDK waits for that settlement, the gateway exiting, or the
   * reader failing. Set a deadline only when the host has its own startup
   * budget: running out throws `InitOutcomeUnknownError`, because the gateway
   * may already have changed native state, and the gateway is asked to shut
   * down. The deadline is noticed on this process's event loop: if the loop
   * is busy when it passes, an init that has settled by the time the loop is
   * free again is reported as it settled.
   */
  initDeadline(ms: number | null): this {
    if (ms !== null && (typeof ms !== "number" || !Number.isFinite(ms) || ms <= 0)) {
      throw new TypeError("initDeadline must be a positive finite number of milliseconds or null");
    }
    this._config.initDeadlineMs = ms;
    return this;
  }

  /**
   * Observe the gateway's startup phases while `connect()` waits.
   *
   * A gateway that accepted `meta/init` names each startup phase as it enters
   * it (`storage` ... `restore` ... `serve`, and `cleanup` before a failed
   * settlement). `handler` is called once per phase with an `InitProgress`
   * (`initId` and `phase`, as the gateway sent them), in the gateway's order.
   * Every call happens before `connect()` resolves or rejects, and none after
   * it:
   *
   * ```ts
   * const rt = await Meta.builder()
   *   .mob("mob.toml")
   *   .onInitProgress((progress) => console.log(`gateway: ${progress.phase}`))
   *   .build();
   * ```
   *
   * If the wait ends with `InitOutcomeUnknownError`, the error's `lastPhase`
   * is the last phase the handler was given.
   *
   * The handler only observes. Its return value is ignored; what it throws,
   * or a promise it returns that rejects, is reported with `console.warn` and
   * dropped, and the init goes on. `null` removes it. An older gateway that
   * answers `meta/init` with one final response sends no phases, so the
   * handler is never called.
   *
   * Keep it short. The gateway asks for no answer to a progress line, so it
   * never waits for the handler itself. A handler that blocks does hold up
   * this process's event loop, which also runs the provider callbacks the
   * gateway makes during startup (one that arrives meanwhile starts only
   * when the handler returns, while the gateway's bound on it keeps running)
   * and notices `initDeadline` (a deadline that passes meanwhile is noticed
   * when the handler returns, and an init that has settled by then is
   * reported as it settled).
   */
  onInitProgress(handler: InitProgressHandler | null): this {
    this._config.initProgressHandler = checkedInitProgressHandler(handler);
    return this;
  }

  modules(moduleSpecs: unknown[]): this {
    this._config.modules = moduleSpecs;
    return this;
  }

  /**
   * Enable persistent state at the given path.
   *
   * When set, the gateway creates SQLite-backed session/runtime state,
   * Meta metadata, console logs, and binary blob storage under this
   * directory. Mob storage remains in-memory.
   */
  persistentState(path: string): this {
    this._config.persistentState = path;
    return this;
  }

  /** Set a RosterProvider. */
  rosterProvider(provider: RosterProvider): this {
    this._config.rosterProvider = provider;
    return this;
  }

  /** Set an AgentCustomizer. */
  agentCustomizer(customizer: AgentCustomizer): this {
    this._config.agentCustomizer = customizer;
    return this;
  }

  /** Set a TopologyProvider. */
  topologyProvider(provider: TopologyProvider): this {
    this._config.topologyProvider = provider;
    return this;
  }

  /**
   * Resolve scoped credentials immediately before each committed detached
   * attempt. Resolved values remain host-local and never cross job RPC.
   */
  jobCredentials(resolver: JobCredentialResolver): this {
    if (typeof resolver !== "function") {
      throw new TypeError("job credential resolver must be callable");
    }
    this._config.jobCredentialResolver = resolver;
    return this;
  }

  async build(): Promise<MetaRuntime> {
    this._validateConfig();
    this._applyConventionDefaults();
    // Dynamic import to break circular dep (runtime imports from builder config type)
    const { MetaRuntime } = await import("./runtime.js");
    try {
      return await MetaRuntime._create(this._config);
    } catch (failure) {
      this._sayConventionFilesOfARefusedStart(failure);
      throw failure;
    }
  }

  /**
   * Say once which files this builder applied by convention, when the
   * gateway refused the start: the program named none of them, so the
   * refusal alone does not say where a refused file came from.
   */
  private _sayConventionFilesOfARefusedStart(failure: unknown): void {
    const refusal = failure instanceof GatewayStartupCleanupError ? failure.startupError : failure;
    const applied = this._conventionApplied
      .filter(({ option, path }) => this._config[option] === path)
      .map(({ path, what }) => `${path} (${what})`);
    if (applied.length > 0 && isRpcError(refusal)) {
      console.warn(
        "[meta] the gateway refused this start. The builder applied these files by " +
          "convention, from the working directory, because no builder method named one: " +
          applied.join(", "),
      );
    }
  }

  private _validateConfig(): void {
    const declaredRunnables = new Set(this._config.hostRunnables ?? []);
    for (const name of this._config.scheduleFireHandlers?.keys() ?? []) {
      if (!declaredRunnables.has(name)) {
        throw new Error(`host runnable handler is not declared: ${JSON.stringify(name)}`);
      }
    }
    if (this._config.preparedApplication && this._config.mobConfigPath) {
      throw new Error("preparedApplication() and mob() are mutually exclusive");
    }
    if (this._config.gatewayTransportFactory && !this._config.gatewayBin) {
      throw new Error("gatewayTransport() requires gateway()");
    }
    if (
      this._config.declareSpecUpdateExpectedRevision !== undefined &&
      this._config.declareSpecUpdateExpectedRevision !== null
    ) {
      if (!this._config.mobConfigPath && !this._config.preparedApplication) {
        throw new Error(
          "declareSpecUpdate() requires mob() or preparedApplication() to supply " +
            "the replacement definition",
        );
      }
      if (!this._config.persistentState) {
        throw new Error(
          "declareSpecUpdate() requires persistentState() because ephemeral mob " +
            "storage has no durable definition to update",
        );
      }
    }
  }

  private _applyConventionDefaults(): void {
    if (this._config.consoleConfigPath === null) {
      const candidate = "config/console.toml";
      if (existsSync(candidate)) {
        this._config.consoleConfigPath = candidate;
        this._conventionApplied.push({ option: "consoleConfigPath", path: candidate, what: "console" });
      }
    }

    if (this._config.accessConfigPath === null) {
      const candidate = "config/access.toml";
      if (entryPresent(candidate)) {
        this._config.accessConfigPath = candidate;
        this._conventionApplied.push({
          option: "accessConfigPath",
          path: candidate,
          what: "access control",
        });
      }
    }

    if (this._config.gatingConfigPath === null) {
      const candidate = "config/gating.toml";
      if (entryPresent(candidate)) {
        this._config.gatingConfigPath = candidate;
        this._conventionApplied.push({ option: "gatingConfigPath", path: candidate, what: "gating" });
      }
    }

    if (this._config.routingConfigPath === null) {
      const candidate = "deployment/routing.toml";
      if (existsSync(candidate)) {
        this._config.routingConfigPath = candidate;
        this._conventionApplied.push({ option: "routingConfigPath", path: candidate, what: "routing" });
      }
    }

  }
}

/**
 * Whether the lookup of `path` finds an entry or fails other than with
 * ENOENT. Discovery for a file whose presence opts into a security control:
 * only ENOENT (nothing there, including a missing or dangling parent) means
 * "off". A directory, a dangling final link, ENOTDIR or any other lookup
 * error is reported so the strict loader handles it.
 */
function entryPresent(path: string): boolean {
  try {
    lstatSync(path);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException).code !== "ENOENT";
  }
}

// -- Meta static factory ------------------------------------------------

export class Meta {
  static builder(): MetaBuilder {
    return new MetaBuilder();
  }
}
