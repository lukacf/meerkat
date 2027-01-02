import type {
  ActivityFilterPreset,
  ConsoleInteractionRejectedError,
  ExperienceSectionMeta,
  GatingActionRequest,
  GatingActionResult,
  IdentityStatusRow,
  IdentityInspectViewState,
  ReplayUnavailableError,
  ResponsePhase,
  RoutingSectionView,
  SidebarWatchFields,
  ToolCallAccumulatorState,
  TopologyEndpointRef,
} from "@console-core";

export interface ConsoleFrame {
  id: string;
  event: string;
  identity?: string;
  /**
   * The mob a frame names beside its member, as the gateway sent it; absent
   * for the launch mob's. The transport reads it to key the frame by its
   * member's row and hands the frame over without it.
   */
  mobId?: string;
  interactionId?: string;
  timestampMs?: number;
  cursor?: string;
  runtimeKey?: string;
  sessionId?: string;
  status?: string;
  sourceKind?: string;
  sourceCursor?: string;
  frameVersion?: number;
  updatedAtMs?: number;
  turnId?: string;
  runId?: string;
  data: unknown;
}

export interface ConsoleTimelineAccepted {
  interaction_id: string;
  identity: string;
  conversation_id?: string;
  session_id?: string;
  input_frame_id?: string;
  cursor?: string;
  status?: string;
}

export interface ConsoleTimelinePage {
  frames: ConsoleFrame[];
  nextCursor?: string;
  latestCursor?: string;
  exhausted?: boolean;
  available: boolean;
}

export type ConsoleGatewayInteractionRejectedError = ConsoleInteractionRejectedError;

export interface ConsoleAgentAffordances {
  addressable?: boolean;
  can_send_message?: boolean;
  /** Under enforced access: whether the viewer may change the agent's
   * console schedules (`agent.send` and `schedule.manage`). Absent
   * otherwise, where `can_send_message` decides. */
  can_manage_schedules?: boolean;
  can_retire?: boolean;
  can_respawn?: boolean;
  /** Whether the gateway resets the agent (`meta/reset`) for the viewer.
   * False for a member of a nested mob: the gateway resets, respawns, stops
   * and forks the members of its own mob only. Absent on a gateway that
   * does not say; Reset is then offered as it was. */
  can_reset?: boolean;
  /** Whether the gateway stops a run of the agent (`meta/stop_member_run`)
   * for the viewer. Absent on a gateway that does not say. */
  can_stop_run?: boolean;
  /** Whether the gateway forks the agent's conversation into a side chat
   * (`meta/fork_member`). Absent on a gateway that does not say. */
  can_fork_side_chat?: boolean;
  /** Whether the viewer may change this agent's record (edit, archive)
   * where the console serves changes of agents. Absent on a gateway that
   * serves none. */
  can_change_identity?: boolean;
  /** Whether the viewer may remove this agent for good. */
  can_remove_identity?: boolean;
  runtime_mode?: string;
}

export interface ConsoleModelCapabilities {
  image_input?: boolean;
}

export interface ConsoleAgent extends SidebarWatchFields {
  identity?: string;
  agent_id: string;
  member_id: string;
  session_id?: string;
  label: string;
  kind: string;
  role?: string;
  state?: string;
  addressability?: IdentityStatusRow["addressability"];
  generation?: number;
  progress?: IdentityStatusRow["progress"];
  response_phase?: ResponsePhase;
  wired_to?: string[];
  labels?: Record<string, string>;
  presentation_group?: string;
  group?: string;
  subgroup?: string;
  addressable?: boolean;
  affordances?: ConsoleAgentAffordances;
  model_capabilities?: ConsoleModelCapabilities;
  /** The source agent's identity when this agent is a side chat: a
   * human's branch of that agent's conversation (`meta/fork_member`),
   * as the runtime's roster records the fork. */
  side_chat_of?: string;
  /** Who may see this side chat, as the server decided it for the viewer:
   * private to the viewer, private to the person who opened it (the viewer
   * is an access admin), or shared with everyone who may see its source. */
  side_chat_audience?: SideChatAudience;
  /** The agent's newest console activity, in milliseconds since the epoch,
   * as the console's frame log recorded it. Advisory: absent means unknown. */
  last_activity_ms?: number;
  /** The mob the agent is a member of: the console's own mob, or a mob
   * nested under one of its members, or one no member owns. */
  mob_id?: string;
  unobserved?: IdentityStatusRow["unobserved"];
}

export interface ConsoleExperienceAgentSnapshotRow extends Partial<IdentityStatusRow>, SidebarWatchFields {
  identity?: string;
  agent_id?: string;
  member_id?: string;
  session_id?: string;
  label?: string;
  kind?: string;
  role?: string;
  state?: string;
  session_id?: string;
  response_phase?: ResponsePhase;
  wired_to?: string[];
  labels?: Record<string, string>;
  presentation_group?: string;
  group?: string;
  subgroup?: string;
  addressable?: boolean;
  affordances?: ConsoleAgentAffordances;
  model_capabilities?: ConsoleModelCapabilities;
  side_chat_of?: string;
  side_chat_audience?: string;
  last_activity_ms?: number;
  mob_id?: string;
}

/** Who may see a side chat: `private_to_you` (the viewer opened it on a
 * console with sign-in), `private_to_creator` (someone else did, and the
 * viewer sees it as an access admin) or `shared` (everyone who may see its
 * source: a console without sign-in, or a side chat opened before side chats
 * were private). */
export type SideChatAudience = "private_to_you" | "private_to_creator" | "shared";

export interface ConsoleSidebarButtonConfig {
  id: string;
  label: string;
  control?: string;
  href?: string;
  /** Same-origin path of a docked operator panel (trusted operator code). */
  panel?: string;
  target?: string;
  icon_name?: string;
  iconName?: string;
}

export interface ConsoleSidebarUiConfig {
  visible_controls?: string[];
  hidden_controls?: string[];
  buttons?: ConsoleSidebarButtonConfig[];
}

export interface ConsoleAgentListConfig {
  group_by?: string[];
  subgroup_by?: string[];
  section_order?: string[];
  fallback_group?: string;
  fallback_subgroup?: string;
  collapse_single_subgroup?: boolean;
  default_pinned_agent_ids?: string[];
  badges?: ConsoleAgentBadgeConfig[];
  sections?: ConsoleAgentSectionConfig[];
}

export interface ConsoleAgentBadgeConfig {
  id: string;
  label: string;
  field: string;
  tone?: string;
}

export interface ConsoleAgentSectionConfig {
  name: string;
  collapsed?: boolean;
  empty_title?: string;
  empty_text?: string;
}

export interface ConsoleBrandingConfig {
  label?: string;
  logo_url?: string;
  logo_alt?: string;
}

export interface ConsoleAppearanceConfig {
  default_theme?: string;
  default_variant?: string;
}

export interface ConsoleEnvironmentConfig {
  label?: string;
}

export interface ConsoleLayoutConfig {
  initial_preset?: string;
  initial_control?: string;
  initial_agent?: string;
  sidebar_collapsed?: boolean;
}

export interface ConsoleRailFilterPresetConfig {
  id: string;
  label: string;
  watchedOnly?: boolean;
  alertLevels?: string[];
}

export interface ConsoleRailUiConfig {
  visible?: boolean;
  collapsed?: boolean;
  active_preset_id?: string;
  empty_text?: string;
  filter_presets?: ConsoleRailFilterPresetConfig[];
}

export interface ConsoleActionsUiConfig {
  inspect_label?: string;
  chat_label?: string;
  send_label?: string;
  respawn_label?: string;
  retire_label?: string;
  reset_label?: string;
  show_inspect?: boolean;
  show_chat?: boolean;
  show_respawn?: boolean;
  show_retire?: boolean;
  show_reset?: boolean;
}

export interface ConsoleAttentionSourceConfig {
  id: string;
  label: string;
  /** Same-origin path answering {"items": [...]} (host-provided attention items). */
  url: string;
  /** Same-origin path where the host decides an approval; `{decision_id}` is filled in. */
  decide_href?: string;
}

export interface ConsoleAttentionUiConfig {
  sources?: ConsoleAttentionSourceConfig[];
}

/** The host's sign-out (console configuration `[sign_out]`): a same-origin
 * path, followed with a GET link or submitted as a POST form. */
export interface ConsoleSignOutConfig {
  href: string;
  method?: "get" | "post";
}

export interface ConsoleUiConfig {
  /** Trusted same-origin ES modules exporting a ConsolePanel. */
  panel_modules?: string[];
  /** Isolated MCP Apps proxy origin. Omit to retain text-only tool results. */
  mcp_apps_sandbox_url?: string;
  title?: string;
  brand?: ConsoleBrandingConfig;
  appearance?: ConsoleAppearanceConfig;
  environment?: ConsoleEnvironmentConfig;
  layout?: ConsoleLayoutConfig;
  rail?: ConsoleRailUiConfig;
  sidebar?: ConsoleSidebarUiConfig;
  agent_list?: ConsoleAgentListConfig;
  actions?: ConsoleActionsUiConfig;
  attention?: ConsoleAttentionUiConfig;
  sign_out?: ConsoleSignOutConfig;
}

export interface ConsolePolicyConfig {
  fetch_timeout_ms?: number;
  read_only?: boolean;
}

export interface ConsoleTopologyNode {
  identity?: string;
  /** Optional canonical endpoint metadata for topology-aware hosts. */
  ref?: TopologyEndpointRef;
  label?: string;
  role?: string;
  state?: string;
  wired_to?: string[];
  labels?: Record<string, string>;
  presentation_group?: string;
  group?: string;
  subgroup?: string;
  addressable?: boolean;
  unobserved?: IdentityStatusRow["unobserved"];
  /** The mob of the node's member (`/console/experience` names it). */
  mob_id?: string;
}

/** One mob `/console/experience` lists (`topology.live_snapshot.mobs`). */
export type ConsoleMob = import("@console-core").ConsoleMobEntry;

export interface ConsoleHealthSnapshot {
  loaded_modules?: unknown[];
  loaded_module_count?: number;
  /** `null` when nothing observed whether the mob runs; `unobserved` names it. */
  running?: boolean | null;
  identities?: IdentityStatusRow[];
  unobserved?: IdentityStatusRow["unobserved"];
}

type ConsoleExperienceSection<T> = T & Partial<ExperienceSectionMeta>;

export interface ProfileCapabilities {
  instance_count?: number;
  addressable?: boolean;
  has_wiring?: boolean;
}

export interface RuntimeCapabilities {
  can_spawn_members?: boolean;
  can_send_messages?: boolean;
  can_wire_members?: boolean;
  can_retire_members?: boolean;
  available_spawn_modes?: string[];
  profile_capabilities?: Record<string, ProfileCapabilities>;
}

export interface ConsoleExperience {
  /** Same-origin file service for the authenticated launch team. */
  files?: { available: boolean; can_manage: boolean; can_send?: boolean };
  /** Native stores currently registered with a shared console. */
  panel_runtimes?: import("@console-core").ConsoleExperience["panel_runtimes"];
  /** Opaque server-owned runtime and principal scope for browser persistence. */
  storage_scope?: string;
  /**
   * Whether the gateway's send dedupe records survive a restart, read from
   * the store it actually uses. Absent on older gateways. The console
   * resends an uncertain message (same idempotency key) only when true.
   */
  send_dedupe?: { durable?: boolean };
  /**
   * The console bundle the gateway serves: the version in its page's
   * `console-app.js?v=`. Absent on older gateways. A page that runs another
   * bundle says that it is out of date.
   */
  console_bundle?: string;
  contract_version?: string;
  runtime_id?: string;
  console_config?: ConsoleUiConfig;
  console_policy?: ConsolePolicyConfig;
  runtime_capabilities?: RuntimeCapabilities;
  agent_sidebar?: ConsoleExperienceSection<{
    title?: string;
    live_snapshot?: {
      agents?: ConsoleExperienceAgentSnapshotRow[];
    };
  }>;
  activity_feed?: ConsoleExperienceSection<{
    title?: string;
    filter_presets?: ActivityFilterPreset[];
    active_preset_id?: string;
  }>;
  identity_status?: ConsoleExperienceSection<{
    title?: string;
    rows?: IdentityStatusRow[];
  }>;
  chat_inspector?: ConsoleExperienceSection<{
    title?: string;
    inspect_identity_method?: string;
    live_snapshot?: IdentityInspectViewState | null;
  }>;
  flows?: ConsoleExperienceSection<{
    title?: string;
    evaluate_method?: string;
    dispatch_method?: string;
  }>;
  session_history?: ConsoleExperienceSection<{
    title?: string;
    source_method?: string;
  }>;
  routing?: ConsoleExperienceSection<RoutingSectionView & {
    title?: string;
  }>;
  gating?: ConsoleExperienceSection<{
    title?: string;
    decide_method?: string;
    pending?: unknown[];
    audit?: unknown[];
  }>;
  topology?: ConsoleExperienceSection<{
    title?: string;
    live_snapshot?: {
      nodes?: ConsoleTopologyNode[];
      node_count?: number;
      /**
       * The id of the mob whose members the topology shows, when one mob is
       * known: a runtime's console names its own mob, a shared console its
       * one registered runtime's. Absent names no team.
       */
      mob_id?: string;
      /**
       * Every mob the console lists for the caller: its own mob, the mobs
       * nested under its members at any depth, and any mob no member owns.
       * Absent on a gateway that lists no more than its own mob.
       */
      mobs?: ConsoleMob[];
    };
  }>;
  health_overview?: ConsoleExperienceSection<{
    title?: string;
    live_snapshot?: ConsoleHealthSnapshot;
  }>;
  access?: ConsoleAccessSection;
  voice?: { available?: boolean; readiness_method?: string };
  memory?: ConsoleMemorySection;
  workgraph?: ConsoleWorkGraphSection;
  identity_changes?: ConsoleIdentityChangesSection;
}

/// Per-caller standing on changes of the team's long-term agents, projected
/// by `/console/experience`. `available` says whether this console serves the
/// changes to the caller at all; `can_create` gates New agent, `can_change`
/// the edit, archive and unarchive of an agent and `can_remove` its removal.
/// Advisory: the gateway judges every change again when it is sent.
export interface ConsoleIdentityChangesSection {
  available?: boolean;
  can_create?: boolean;
  can_change?: boolean;
  can_remove?: boolean;
}

/// Per-caller WorkGraph standing, projected by `/console/experience` when a
/// WorkGraph service is wired on the runtime. `available && can_view` gates
/// the WorkGraph nav entry; `can_manage` gates operator actions (claim/close/
/// confirm/attention mutations) on the inline card and the panel.
export interface ConsoleWorkGraphSection {
  available?: boolean;
  can_view?: boolean;
  can_manage?: boolean;
}

/// Per-caller memory-panel standing, projected by `/console/experience` when a
/// memory panel is wired on the runtime. `can_read` gates the Memory nav entry;
/// `can_review_quarantine` gates the quarantine tab.
export interface ConsoleMemorySection {
  available?: boolean;
  can_read?: boolean;
  can_review_quarantine?: boolean;
}

/// Per-caller access standing, projected by `/console/experience` when an
/// access controller is wired on the runtime.
export interface ConsoleAccessSection {
  available?: boolean;
  enabled?: boolean;
  subject?: string | null;
  groups?: string[];
  can_administer?: boolean;
}

export interface ConsoleAccessStatus extends ConsoleAccessSection {
  conditional_mutations?: string;
  owner_instance?: string;
  revision?: number;
  is_admin?: boolean;
  actions?: string[];
}

export interface ConsoleAccessRule {
  id: string;
  description?: string;
  effect?: "allow" | "deny";
  subjects?: string[];
  groups?: string[];
  /** Permission keys and patterns. A tool the rule lets a person add to an
   * agent (or denies) is an entry of its own, `agent.tools.assign:<tool
   * name>`: the rule has no other member for tools. */
  actions: string[];
  agents?: string[];
  roles?: string[];
  match_labels?: Record<string, string>;
  /** The mobs whose agents the rule selects: absent for the default mob's,
   * "*" for every mob. Set in the access file; the Console keeps it. */
  mobs?: string[];
}

export interface ConsoleAccessGroup {
  description?: string;
  members?: string[];
}

export interface ConsoleAccessConfig {
  enabled?: boolean;
  admins?: string[];
  groups?: Record<string, ConsoleAccessGroup>;
  rules?: ConsoleAccessRule[];
}

/** Captured with the protected config read, never rebased by a display refresh. */
export interface ConsoleAccessEditBase {
  owner_instance: string;
  revision: number;
  config: ConsoleAccessConfig;
}

export interface ConsoleAccessSaveFailure {
  kind: "revision_conflict" | "owner_changed" | "unavailable" | "invalid" | "failed";
  /** An invalid configuration's reason token, when the owner sent one. */
  reason?: string;
  /** The owner's text that says what is wrong, when it sent one. */
  detail?: string;
}

export type ConsoleAccessSaveResult = void | boolean | ConsoleAccessSaveFailure;

// ── Memory panel (read-only) ──────────────────────────────────────────────
// Shapes mirror the server contract for the `meta/memory/panel/*`
// JSON-RPC methods. All fields are best-effort/optional on the client so the
// panel degrades gracefully across runtime versions.

export type MemoryRecordScope =
  | { scope: "identity"; realm: string; identity: string }
  | { scope: "mob"; realm: string; mob: string }
  | { scope: "operator"; realm: string; operator: string }
  | { scope: "realm"; realm: string };

export type MemoryRecordKind =
  | "preference"
  | "fact"
  | "gotcha"
  | "procedure"
  | "relationship"
  | "open_loop"
  | "reference";

export type MemoryTrust =
  | "untrusted"
  | "agent_observed"
  | "agent_verified"
  | "application"
  | "operator";

export type MemoryRecordStatus =
  | { status: "active" }
  | { status: "superseded"; by?: string }
  | { status: "quarantined"; reason?: string }
  | { status: "tombstoned" };

export interface MemoryEvidenceRef {
  session_id?: string;
  generation?: number;
  revision?: string;
  range?: [number, number];
}

export type MemoryAuthor =
  | { author: "agent"; identity?: string }
  | { author: "steward"; run_id?: string }
  | { author: "distiller"; run_id?: string }
  | { author: "operator"; principal?: string }
  | { author: "application" };

export interface MemoryProvenance {
  evidence?: MemoryEvidenceRef[];
  author?: MemoryAuthor;
  verification?: {
    checked?: string;
    evidence?: MemoryEvidenceRef[];
  };
}

export interface MemoryUsage {
  /** Present only when this revision has no readable lifetime counters. */
  status?: "unmeasured" | "unreadable";
  injected_count?: number;
  last_injected_at_ms?: number;
  explicit_recall_count?: number;
  last_recalled_at_ms?: number;
  judged_useful_count?: number;
  last_useful_at_ms?: number;
}

export interface MemoryPanelRecord {
  id: string;
  scope: MemoryRecordScope;
  kind: MemoryRecordKind;
  title: string;
  description?: string;
  tags?: string[];
  provenance?: MemoryProvenance;
  trust: MemoryTrust;
  status: MemoryRecordStatus;
  supersedes?: string;
  derived_from?: string[];
  working_set_rank?: number;
  created_at_ms?: number;
  updated_at_ms?: number;
  usage?: MemoryUsage;
  body_bytes?: number;
  /// The durable taint marker: the record landed quarantined or descends
  /// from one that did.
  ever_quarantined?: boolean;
}

export interface MemoryFullRecord extends Omit<MemoryPanelRecord, "body_bytes"> {
  body: string;
  /// Detail-only: the content hash a quarantine decision binds to.
  content_hash?: string;
  /// Detail-only: the record's content was purged (a retired record with no
  /// text left).
  purged?: boolean;
}

/// The answer to meta/agent_memory/forget_in_scope.
export interface MemoryForgetInScopeResult {
  memory_id: string;
  deleted: boolean;
}

/// The answer to meta/agent_memory/purge: every record whose content was
/// blanked (the record and the earlier versions it replaced).
export interface MemoryPurgeResult {
  memory_id: string;
  purged: boolean;
  purged_ids: string[];
}

export interface MemoryInjectionEntry {
  record_id: string;
  identity: string;
  session_key?: string;
  surface: "build" | "turn";
  at_ms: number;
}

export interface MemoryPendingPromotion {
  realm: string;
  pending_id: string;
  record_id: string;
  scope_kind: string;
  scope_key: string;
  rationale?: string;
  status?: string;
  created_at_ms?: number;
}

export interface MemoryDreamRun {
  realm: string;
  run_id: string;
  first_op_at_ms?: number;
  last_op_at_ms?: number;
  ops?: number;
  op_kinds?: Record<string, number>;
  quarantined_ops?: number;
  memory_ids?: string[];
  rationales?: string[];
}

export interface MemoryPanelRecordsResult {
  records: MemoryPanelRecord[];
  next_cursor: string | null;
  realms: string[];
}

export interface MemoryPanelRecordResult {
  realm: string;
  record: MemoryFullRecord;
  chain: MemoryPanelRecord[];
  injections: MemoryInjectionEntry[];
}

export type MemoryQuarantineVerdict = "release" | "tombstone";

/// One record as it stands after a quarantine decision, read back from the
/// store (meta/memory/quarantine/decide).
export interface MemoryReviewedRecordReceipt {
  memory_id: string;
  scope: MemoryRecordScope;
  kind: MemoryRecordKind;
  status: MemoryRecordStatus;
  trust: MemoryTrust;
  ever_quarantined: boolean;
  content_hash: string;
  supersedes?: string;
  derived_from: string[];
  created_at_ms: number;
  updated_at_ms: number;
}

export type MemoryQuarantineReviewer =
  | { kind: "operator"; principal: string | null }
  | { kind: "steward"; run_id: string };

/// The committed review a decision result reports; a replay returns the
/// original one.
export interface MemoryQuarantineDecision {
  audit_token: string;
  decided_at_ms: number;
  review: {
    verdict: MemoryQuarantineVerdict;
    reviewer: MemoryQuarantineReviewer;
    origin: string;
    successor?: string;
    expected_content_hash: string;
    origin_quarantine_reason: string;
    expired_promotions?: string[];
    invalidated_promotions?: string[];
    rationale?: string;
  };
}

export interface MemoryQuarantineDecideResult {
  outcome: "released" | "already_released" | "tombstoned" | "already_tombstoned";
  realm: string;
  origin: MemoryReviewedRecordReceipt;
  successor: MemoryReviewedRecordReceipt | null;
  decision: MemoryQuarantineDecision;
  superseded_prior?: string | null;
}

export interface MemoryPanelQuarantineResult {
  records: MemoryPanelRecord[];
  pending_promotions: MemoryPendingPromotion[];
  realms: string[];
}

export interface MemoryPanelDreamsResult {
  runs: MemoryDreamRun[];
  realms: string[];
  /// Access withheld at least one realm's runs (the caller lacks a memory
  /// scope of the realm, or the quarantine review grant while the realm
  /// holds quarantined records). Missing on older servers: read as false.
  withheld_by_access?: boolean;
}

// ── Memory panel Phase-2 read surfaces ────────────────────────────────────

/// One scope row from panel/overview: full store totals per scope, plus the
/// server-computed floor-pressure flag (active records or body bytes at the
/// per-scope floor). `scope_key` is "" for realm scope.
export interface MemoryScopeOverview {
  realm: string;
  scope_kind: "identity" | "mob" | "operator" | "realm" | string;
  scope_key: string;
  active?: number;
  quarantined?: number;
  superseded?: number;
  tombstoned?: number;
  body_bytes?: number;
  floor_pressure?: boolean;
}

export interface MemoryPanelOverviewResult {
  scopes: MemoryScopeOverview[];
  realms: string[];
  floors?: { records?: number; bytes?: number };
}

/// A pending proposal awaiting a dream verdict (titles only — bodies stay
/// behind panel/record once committed). `tainted` is the durable
/// propose-time taint capture.
export interface MemoryProposalEntry {
  realm: string;
  proposal_id: string;
  scope_kind: string;
  scope_key: string;
  title?: string;
  kind?: string;
  author?: string;
  status?: string;
  created_at_ms?: number;
  tainted?: boolean;
}

export interface MemoryPanelProposalsResult {
  proposals: MemoryProposalEntry[];
  realms: string[];
}

/// Realm-wide injection-ledger row. `session_key` is null for build-surface
/// assembly rows (the build composes before a session key exists).
export interface MemoryLedgerEntry {
  realm: string;
  record_id: string;
  identity: string;
  session_key?: string | null;
  surface: "build" | "turn" | string;
  at_ms: number;
}

export interface MemoryPanelInjectionsResult {
  injections: MemoryLedgerEntry[];
  realms: string[];
}

/// A retired identity awaiting its exit-interview harvest dream.
export interface MemoryHarvestEntry {
  realm: string;
  identity: string;
  session_key?: string | null;
  cause?: string;
  retired_at_ms?: number;
}

export interface MemoryPanelHarvestsResult {
  harvests: MemoryHarvestEntry[];
  realms: string[];
}

/// Persisted DreamRun detail (steward verdict sheet): executed phases in
/// order with an outcome note each, the verdict counters, and loud skips.
export interface MemoryDreamRunDetail {
  phases?: Array<[string, string]>;
  verdicts?: Record<string, number>;
  skips?: string[];
}

/// One durable dream_runs row from panel/dream_runs. `detail` degrades to
/// the raw string when the stored JSON does not parse.
export interface MemoryDreamRunSheet {
  realm: string;
  run_id: string;
  partition?: string;
  started_at_ms?: number;
  completed_at_ms?: number;
  ops_committed?: number;
  detail?: MemoryDreamRunDetail | string;
}

export interface MemoryPanelDreamRunsResult {
  runs: MemoryDreamRunSheet[];
  realms: string[];
  /// As MemoryPanelDreamsResult.withheld_by_access.
  withheld_by_access?: boolean;
}

/// An open usage-audit verdict: a dead-weight/correction call awaiting
/// operator review ("memories you might want to correct").
export interface MemoryAuditVerdictEntry {
  realm: string;
  run_id: string;
  record_id: string;
  verdict?: string;
  rationale?: string;
  created_at_ms?: number;
}

export interface MemoryPanelAuditVerdictsResult {
  verdicts: MemoryAuditVerdictEntry[];
  realms: string[];
}

// ── WorkGraph panel (read + gated operator actions) ───────────────────────
// Tolerant mirrors of meerkat-workgraph's typed results, serialized verbatim
// by the `meta/workgraph/*` JSON-RPC methods. All fields optional on the
// client so the panel degrades gracefully across runtime versions.

export interface WorkGraphWireOwnerKey {
  kind?: string;
  id?: string;
}

export interface WorkGraphWireOwner {
  key?: WorkGraphWireOwnerKey;
  display_name?: string;
}

/// How an item's completion is accepted (`WorkCompletionPolicy`, tagged by
/// `kind`): self_attest, host_confirmed, principal_confirmed, supervisor
/// (with `owner_key`) or reviewer_quorum (with `threshold`).
export interface WorkGraphWireCompletionPolicy {
  kind?: string;
  owner_key?: WorkGraphWireOwnerKey;
  threshold?: number;
}

export interface WorkGraphOperational {
  work_ref?: { realm_id?: string; namespace?: string; item_id?: string };
  revision?: number;
  state?: "ready" | "queued" | "executing" | "waiting" | "deferred" | "terminal" | "unknown";
  claim?: "unclaimed" | "leased" | "expired" | "indefinite";
  ready?: boolean;
  waiting_on?: Array<{ kind?: string; item_id?: string; at?: string }>;
  running?: { mob_id?: string; flow_id?: string; run_id?: string; observed_at?: string };
  queued?: { mob_id?: string; flow_id?: string; run_id?: string; observed_at?: string };
  dispositions?: unknown[];
  display_holder?: WorkGraphWireOwnerKey;
  progress_at?: string;
  stale?: boolean;
}

export interface WorkGraphWireItem {
  operational?: WorkGraphOperational;
  id?: string;
  realm_id?: string;
  namespace?: string;
  title?: string;
  description?: string;
  status?: string;
  priority?: string;
  labels?: string[];
  owner?: WorkGraphWireOwner;
  claim?: { owner?: WorkGraphWireOwner; claimed_at?: string; lease_expires_at?: string };
  revision?: number;
  /// Earliest availability constraint, not an intended finish time;
  /// other readiness gates still apply.
  due_at?: string;
  /** Informational finish-by target; never a readiness gate. */
  finish_by?: string;
  wait_note?: { reason: string; resume_when: string };
  not_before?: string;
  snoozed_until?: string;
  completion_policy?: WorkGraphWireCompletionPolicy;
  /// The item's stored machine state. The Console reads nothing of it:
  /// `unresolved_blocker_count` is what the runtime counted when it last
  /// checked the item (at a claim, or at a host's readiness sweep), so it
  /// can lag the edges. The snapshot's `ready_item_ids` and its blocks
  /// edges are the truth at the read.
  machine_state?: { unresolved_blocker_count?: number };
  created_at?: string;
  updated_at?: string;
  terminal_at?: string;
  evidence_refs?: Array<{ kind?: string; id?: string; label?: string; summary?: string }>;
}

export interface WorkGraphWireEdge {
  realm_id?: string;
  namespace?: string;
  kind?: string;
  from_id?: string;
  to_id?: string;
}

export interface WorkGraphWireBinding {
  binding_id?: string;
  work_ref?: { realm_id?: string; namespace?: string; item_id?: string };
  /// `kind` is "session" (with `session_id`) or "lowered_owner" (with
  /// `owner_key`; the server lowers an identity target to its owner key).
  target?: { kind?: string; session_id?: string; owner_key?: WorkGraphWireOwnerKey };
  mode?: string;
  status?: { state?: string; until?: string };
  machine_state?: { revision?: number };
  created_at?: string;
  updated_at?: string;
}

export interface WorkGraphWireEvent {
  realm_id?: string;
  namespace?: string;
  seq?: number;
  item_id?: string;
  kind?: string;
  at?: string;
  payload?: unknown;
}

/// `meta/workgraph/snapshot` result (WorkGraphSnapshot verbatim).
export interface WorkGraphSnapshotResult {
  /// Reader-visible history before the page cut on an operational working set.
  finished_counts?: { total: number; failed: number };
  operational?: boolean;
  supports_disposition?: boolean;
  supports_wait_note?: boolean;
  realm_id?: string;
  namespace?: string;
  all_namespaces?: boolean;
  captured_at?: string;
  event_high_water_mark?: number;
  items?: WorkGraphWireItem[];
  edges?: WorkGraphWireEdge[];
  attention?: WorkGraphWireBinding[];
  ready_item_ids?: string[];
  /// How many items match before the limit, and whether the limit cut them;
  /// absent only from a runtime that predates them.
  total_items?: number;
  truncated?: boolean;
  next_cursor?: string;
  anchor_event_seq?: number;
  changed_since_anchor?: boolean;
}

/// `meta/workgraph/events` result: one page of the ledger's events,
/// ascending from `after_seq`.
export interface WorkGraphEventsResult {
  events?: WorkGraphWireEvent[];
  /// Events exist after the last one returned (the page was cut at its
  /// limit or at the runtime's size budget). Absent from a runtime that
  /// predates the field, which does not mean the page is complete.
  truncated?: boolean;
  /// Where the next page starts: pass back as `after_seq`.
  next_after_seq?: number;
  event_high_water_mark?: number;
}

export interface ConsoleModulesResponse {
  modules?: unknown[];
}

export interface ConsoleGatingActionPayload extends GatingActionRequest {}

export interface ConsoleGatingActionResponse extends GatingActionResult {}

export interface ConsoleReplayUnavailablePayload extends ReplayUnavailableError {}

export interface ConsoleToolAccumulatorSnapshot extends ToolCallAccumulatorState {}
