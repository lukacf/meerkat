import { compareDisplayNames } from "../../../packages/console-core/src/display-order";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import { ApprovalAttention, useApprovalViewer } from "../../../packages/console-components/src/conversation/approval-card";
import { CopyButton } from "../../../packages/console-components/src/copy-button";
import { copyTextToClipboard } from "../../../packages/console-components/src/shared";
import { IconButton } from "../../../packages/console-components/src/panel-kit/button";
import { OverflowMenu, type MenuEntry } from "../../../packages/console-components/src/panel-kit/menu";
import { RelativeTime } from "../../../packages/console-components/src/panel-kit/relative-time";
import { StatusMark } from "../../../packages/console-components/src/panel-kit/status-mark";
import { SearchField, SelectField } from "../../../packages/console-components/src/panel-kit/toolbar";
import { ViewOptions, type ViewOptionsControl } from "../../../packages/console-components/src/panel-kit/view-options";
import { Sparkline } from "../../../packages/console-components/src/viz/charts/sparkline";
import { approvalAudience, type ApprovalViewer, type PendingApprovalSnapshot } from "../../../packages/console-core/src/pending-approvals";
import { countedQuestionSets } from "../../../packages/console-core/src/pending-questions";
import React from "react";
import { findSpawnHost, isCommanderLike, isSpawnedDelegateLike } from "../lib/agent-hosts";
import { lowerBound } from "../lib/virtual-rows";
import {
  DEFAULT_CONSOLE_SIDEBAR_VIEW,
  SECTION_COLLAPSE_STORAGE_PREFIX,
  SIDEBAR_AGENT_ORDER_STORAGE_PREFIX,
  SIDEBAR_PINS_STORAGE_PREFIX,
  SIDEBAR_SECTION_ORDER_STORAGE_PREFIX,
  SIDEBAR_SUBGROUP_ORDER_STORAGE_PREFIX,
  SIDEBAR_VIEW_STORAGE_PREFIX,
  SUBGROUP_COLLAPSE_STORAGE_PREFIX,
  applyConsoleNavigationReorderIntent,
  applyConsoleSidebarOrder as applySidebarOrder,
  nestedMobIdsOfMembers,
  capConsoleSidebarAgentOrder,
  consoleMobTree,
  listConsoleSidebarAgentOrder,
  listedMobOf,
  mobAndNestedIds,
  mobCreatorNamer,
  mobFullName,
  mobStateTone,
  mobStateWords,
  moveConsoleSidebarOrderKey,
  normalizeConsoleNavigationModel,
  normalizeConsoleSidebarGroupBy,
  normalizeConsoleSidebarSortBy,
  pruneStaleSidebarStorage,
  readConsoleSidebarView,
  readSidebarStringList,
  readSidebarStringSet,
  safeConsoleHref,
  sidebarStorageKey,
  writeConsoleSidebarView,
  writeSidebarStringList,
  writeSidebarStringSet,
  type ConsoleMobNode,
  type ConsoleNavigationModel,
  type ConsoleNavigationNode,
  type ConsoleSidebarDropPosition,
  type ConsoleSidebarSortBy,
  type ConsoleSidebarStorageLike,
  type ConsoleSidebarViewPreferences,
} from "@console-core";
import type {
  ConsoleAgent,
  ConsoleAgentListConfig,
  ConsoleAgentSectionConfig,
  ConsoleFrame,
  ConsoleMob,
  ConsoleSidebarButtonConfig,
} from "../types";
import { Icon } from "../icon";
import { isAgentPinned, operatorPanelPath, sidebarAgentPinId } from "../lib/adapters";
import { agentDisplayTitle, agentKindLabel, responsePhaseWords } from "../lib/agents";
import {
  AGENT_BUCKET_ORDER as SECTION_ORDER,
  agentSectionRuleFor,
  agentSelectorValue,
} from "../lib/agent-buckets";
import {
  AGENT_TYPE_NAMES, agentHealth, agentMembership, isAgentRetired, isAgentWorking,
  type AgentHealth, type AgentStatusTone, type AgentTypeFilter,
} from "../lib/agent-status";
import { useActivityLedger, type ActivityLedgerReader } from "../lib/activity-ledger";
import { classifyFrame } from "../lib/frame-classifier";
import { countRender } from "../lib/render-counts";

export { sidebarAgentPinId } from "../lib/adapters";
export { bucketOf } from "../lib/agent-buckets";
export {
  SECTION_COLLAPSE_STORAGE_PREFIX,
  SIDEBAR_PINS_STORAGE_PREFIX,
  SIDEBAR_SECTION_ORDER_STORAGE_PREFIX,
  SIDEBAR_SUBGROUP_ORDER_STORAGE_PREFIX,
  SUBGROUP_COLLAPSE_STORAGE_PREFIX,
  pruneStaleSidebarStorage,
  readSidebarStringList,
  readSidebarStringSet,
  sidebarStorageKey,
  writeSidebarStringList,
  writeSidebarStringSet,
};

export type NavKind = "topology" | "timeline" | "gating" | "decisions" | "roster" | "routing" | "logs" | "health" | "access" | "memory" | "workgraph" | "workorders" | "files" | "schedules";

/** The roster's row density: the Display setting (B21). */
export type SidebarDensity = "comfortable" | "compact";

/**
 * Something behind a nav entry that needs attention (B14): a count with the
 * tone of its mark (warn: a triangle, crit: a diamond) and the words the nav
 * button's description reads ("2 blocked work items").
 */
export interface SidebarNavAttention {
  count: number;
  tone: "warn" | "crit";
  description: string;
}

interface SidebarProps {
  agents: ConsoleAgent[];
  selectedMemberId: string;
  recentActivity: ConsoleFrame[];
  collapsed: boolean;
  onExpand?: () => void;
  inactive?: boolean;
  visibleControls?: NavKind[];
  customButtons?: ConsoleSidebarButtonConfig[];
  customPanels?: readonly import("@console-core").ConsolePanelDefinition[];
  onOpenCustomPanel?: (id: string) => void;
  grouping?: ConsoleAgentListConfig;
  storageNamespace?: string;
  /**
   * The principal-aware scope of the per-user preferences: the manual agent
   * order and the roster view. Unlike `storageNamespace`, it does not change
   * when the agent-list configuration does. Defaults to `storageNamespace`.
   */
  preferenceScope?: string;
  pinnedAgentIds?: Set<string>;
  approvals?: PendingApprovalSnapshot;
  onOpenApproval?: (pendingId?: string) => void;
  /** Host-provided attention items, counted in "Needs you". */
  hostAttentionCount?: number;
  /**
   * Every mob the console lists (`topology.live_snapshot.mobs`): with more
   * than one, the roster can group agents by mob, as a tree that follows
   * the nesting, and the mob choice applies.
   */
  mobs?: readonly ConsoleMob[];
  /** The console's own mob: an agent row that names no mob is its member. */
  primaryMobId?: string;
  /** The mob choice: the mob shown with the mobs nested under it, or all mobs (null). */
  selectedMobId?: string | null;
  /** Choose a mob (and the mobs nested under it), or all mobs with null. */
  onSelectMob?: (mobId: string | null) => void;
  /**
   * A person opened a mob that is asleep (by its header, or by choosing
   * it): the host wakes it. The roster itself asks nothing of the gateway.
   */
  onOpenMob?: (mobId: string) => void;
  /** The mobs a person's opening is under way for: each reads "Waking". */
  wakingMobIds?: ReadonlySet<string>;
  /**
   * Whether the host has read the mob list yet. The roster decides its
   * default grouping once, from the first list it is given; a host that
   * mounts the roster before its first read passes false until then.
   * Defaults to true once `mobs` or an agent is given.
   */
  mobsLoaded?: boolean;
  /**
   * The ordinals the host keeps for mobs whose name says nothing of its own
   * ("Team 1", "Team 2"), so the roster and the host's other surfaces give a
   * mob one name. The roster keeps its own when the host passes none.
   */
  mobOrdinals?: Map<string, number>;
  /** Replies meant for the signed-in person alone, counted there too. */
  attentionReplyCount?: number;
  /** The open sets of questions agents asked a person, counted in "Needs
   * you" and on the Approvals view, where each is answered. */
  questionSetCount?: number;
  /** The state of the read of those sets. A list that is not ready is not
   * counted on the Approvals view (as approvals that are not read are
   * not), and "Needs you" says so in words beside the count of what was
   * read. */
  questionSetStatus?: "loading" | "ready" | "stale" | "unavailable" | "forbidden" | "unsupported";
  /** The open alerts agents raised to a person, of a list that was read
   * (`countedAlerts`), counted in "Needs you" and on the Approvals view,
   * where each is acknowledged. */
  alertCount?: number;
  /** Comfortable (two-line 44 px rows) or compact (one-line 32 px rows). */
  density?: SidebarDensity;
  /** The view the focused pane shows: its nav entry wears the accent rule. */
  activeControl?: NavKind | null;
  activeCustomPanelId?: string;
  activeOperatorPanelId?: string;
  /** The views the workspace's panes show now: a shown Logs view counts as a visit. */
  openControls?: readonly NavKind[];
  /** Attention the host counts for a nav entry (WorkGraph, Memory); absent until its data has loaded. */
  navAttention?: Partial<Record<NavKind, SidebarNavAttention>>;
  onSelect: (agent: ConsoleAgent) => void;
  onTogglePinnedAgent?: (agent: ConsoleAgent, familyPinIds?: Set<string>) => void;
  onOpenControl: (kind: NavKind) => void;
  /** Opens a configured operator panel button in the dock. */
  onOpenOperatorPanel?: (buttonId: string) => void;
}

/// Nav-item visibility configuration via URL query params:
///
///   ?hide_nav=timeline,gating          ⇒ hide listed kinds (others visible)
///   ?show_nav=topology,roster          ⇒ show only listed kinds
///   ?show_nav=topology&hide_nav=...    ⇒ whitelist wins; hide_nav ignored
///
/// Embedders can drop the query string into the iframe URL without
/// touching the React tree. Reads once on mount; reload to change.
export const ALL_NAV: NavKind[] = ["topology", "timeline", "gating", "decisions", "roster", "routing", "logs", "health", "access", "memory", "workgraph", "workorders", "files", "schedules"];
/** Each nav kind's label: the nav button's accessible name, and the pane menu's. */
export const NAV_LABEL: Record<NavKind, string> = {
  topology: "Topology",
  timeline: "Today",
  gating: "Approvals",
  decisions: "Decision Ledger",
  roster: "Roster",
  routing: "Routing",
  logs: "Logs",
  health: "Health",
  access: "Access",
  memory: "Memory",
  workgraph: "WorkGraph",
  workorders: "Work orders",
  files: "Files",
  schedules: "Schedules",
};
/** Each nav kind's sprite icon: the sidebar's Workbench list and the pane menu. */
export const NAV_ICON: Record<NavKind, string> = {
  topology: "i-topology",
  timeline: "i-today",
  gating: "i-approvals",
  decisions: "i-decisions",
  roster: "i-roster",
  routing: "i-routing",
  logs: "i-logs",
  health: "i-health",
  access: "i-access",
  memory: "i-memory",
  workgraph: "i-workgraph",
  workorders: "i-workorders",
  files: "i-folder",
  schedules: "i-schedules",
};

export function normalizeNavKind(value: unknown): NavKind | null {
  return typeof value === "string" && ALL_NAV.includes(value as NavKind)
    ? value as NavKind
    : null;
}

function parseNavList(raw: string | null): Set<NavKind> {
  const out = new Set<NavKind>();
  if (!raw) return out;
  for (const token of raw.split(",")) {
    const trimmed = token.trim();
    if (ALL_NAV.includes(trimmed as NavKind)) out.add(trimmed as NavKind);
  }
  return out;
}

function visibleNavKinds(): NavKind[] {
  if (typeof window === "undefined") return ALL_NAV;
  const params = new URLSearchParams(window.location.search);
  const show = parseNavList(params.get("show_nav"));
  if (show.size > 0) return ALL_NAV.filter((k) => show.has(k));
  const hide = parseNavList(params.get("hide_nav"));
  if (hide.size > 0) return ALL_NAV.filter((k) => !hide.has(k));
  return ALL_NAV;
}

/**
 * The views the console offers, in nav order: `ALL_NAV`, narrowed by the
 * `?show_nav` / `?hide_nav` query and by the host's visible controls. The
 * sidebar's Workbench list and the pane menu list exactly these.
 */
export function workbenchNavKinds(visibleControls?: readonly NavKind[]): NavKind[] {
  const configured = visibleNavKinds();
  if (!visibleControls) return configured;
  const allowed = new Set(visibleControls);
  return configured.filter((kind) => allowed.has(kind));
}

interface AgentRow {
  agent: ConsoleAgent;
  childOfHost: boolean;
  depth: number;
  parentMemberId?: string | null;
  subgroup?: string | null;
}

/**
 * What a mob's header shows when the roster is grouped by mob: the mob and
 * how deep it sits under the first mob shown.
 */
interface SidebarMobHeader {
  node: ConsoleMobNode;
  depth: number;
}

type SidebarVirtualRow =
  | {
    kind: "section";
    key: string;
    bucket: string;
    count: number;
    collapsed: boolean;
    pinned?: boolean;
    reorderable: boolean;
    /** The key its collapse state is kept under, when not its name. */
    collapseKey?: string;
    /** Set when the section is a mob of the roster grouped by mob. */
    mob?: SidebarMobHeader;
  }
  | { kind: "empty"; key: string; bucket: string; sectionConfig: ConsoleAgentSectionConfig | null }
  | { kind: "subgroup"; key: string; bucket: string; label: string; count: number; collapsed: boolean; storageKey: string; reorderable: boolean }
  /** `container` names the row's siblings: rows that share it can trade places. */
  | { kind: "agent"; key: string; bucket: string; row: AgentRow; container: string };

type SidebarNavigationModel = ConsoleNavigationModel<SidebarVirtualRow>;
type SidebarNavigationNode = ConsoleNavigationNode<SidebarVirtualRow>;

type SidebarOrderKind = "section" | "subgroup" | "agent";

/** What a reorder moves: a section, a subgroup within `bucket`, or an agent among the rows of `container`. */
interface SidebarOrderItem {
  kind: SidebarOrderKind;
  id: string;
  bucket?: string;
  container?: string;
}

interface SidebarDragOver {
  kind: SidebarOrderKind;
  id: string;
  where: SidebarDropPosition;
  /** The row that draws the drop line: after an agent, its last visible descendant. */
  indicatorId: string;
}

interface SidebarDragPreview {
  x: number;
  y: number;
  width: number;
}

type PendingOrderFocus = SidebarOrderItem | { kind: "pin"; id: string; index: number };

/**
 * How agents are ordered among their siblings: the stored manual order, by
 * name, or by last activity. `rank` holds each agent's place in the manual
 * order; `lastActivity` answers an agent's newest activity time, if known.
 */
interface SidebarSortContext {
  sortBy: ConsoleSidebarSortBy;
  rank: ReadonlyMap<string, number>;
  lastActivity: (agent: ConsoleAgent) => number | undefined;
}

/**
 * Row heights the virtual list lays out with; the CSS row heights in
 * styles/sidebar.css must match. An agent row is two lines (name, then role
 * and status) at 44 px, one line at 32 px in compact density.
 */
const SIDEBAR_ROW_HEIGHT = {
  section: 36,
  empty: 58,
  subgroup: 28,
  agent: 44,
} as const;
const SIDEBAR_COMPACT_AGENT_ROW_HEIGHT = 32;

const SIDEBAR_OVERSCAN_PX = 360;
const ROSTER_PULSE_LIMIT = 12;
const PINNED_SECTION_NAME = "Pinned";
const PINNED_SECTION_KEY = "section:__meta_pinned";
/** The roster's one section when it is not grouped by category. */
const FLAT_SECTION_NAME = "All agents";
const FLAT_SECTION_KEY = "section:__meta_all_agents";
/** A mob's header and its agents step in once per nesting level, up to this many levels: deeper mobs keep that indent. */
const MOB_INDENT_CAP = 3;
/** One nesting step, in px. */
const MOB_INDENT_STEP_PX = 8;

/** How far a mob at `depth` and its agents step in: capped, so a deep mob's name keeps its room. */
function mobIndentPx(depth: number): number {
  return Math.min(Math.max(0, depth), MOB_INDENT_CAP) * MOB_INDENT_STEP_PX;
}
/** A drag within this distance of the list's top or bottom edge scrolls the list. */
const SIDEBAR_DRAG_EDGE_PX = 36;
const SIDEBAR_DRAG_EDGE_MAX_STEP_PX = 14;
const EMPTY_ACTIVITY: ReadonlyMap<string, number> = new Map();

function localSidebarStorage(): ConsoleSidebarStorageLike | null {
  if (typeof window === "undefined") return null;
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

/** Whether the user folded the Workbench list away (per user). */
const SIDEBAR_WORKBENCH_STORAGE_PREFIX = "meta-console-sidebar-workbench-collapsed";
/** When the user last had a Logs view in sight (per user): its badge counts errors after it. */
const SIDEBAR_LOGS_SEEN_STORAGE_PREFIX = "meta-console-sidebar-logs-seen";

function readSidebarFlag(storage: ConsoleSidebarStorageLike | null, key: string): boolean {
  try {
    return storage?.getItem(key) === "true";
  } catch {
    return false;
  }
}

function writeSidebarFlag(storage: ConsoleSidebarStorageLike | null, key: string, on: boolean): void {
  try {
    storage?.setItem(key, on ? "true" : "false");
  } catch {
    // Storage full or denied: the choice holds for this session.
  }
}

function readSidebarTime(storage: ConsoleSidebarStorageLike | null, key: string): number {
  try {
    const value = Number(storage?.getItem(key) ?? "");
    return Number.isFinite(value) && value > 0 ? value : 0;
  } catch {
    return 0;
  }
}

function writeSidebarTime(storage: ConsoleSidebarStorageLike | null, key: string, atMs: number): void {
  try {
    storage?.setItem(key, String(Math.floor(atMs)));
  } catch {
    // Storage full or denied: the visit counts for this session.
  }
}

/** Approvals waiting for a decision, once the approvals have loaded, as
 * "Needs you" counts them: a request routed to an approver the viewer does
 * not hold waits for someone else. */
function pendingApprovalCount(snapshot: PendingApprovalSnapshot | undefined, viewer: ApprovalViewer | undefined): number {
  if (!snapshot || snapshot.status !== "ready") return 0;
  return snapshot.requests.filter((request) =>
    request.status === "pending" && snapshot.decisions[request.pendingId]?.phase !== "settled"
    && (!viewer || approvalAudience(request, viewer).kind === "you")).length;
}

/** Agents whose health is a problem, by word ("1 stalled, 2 degraded"); crit when one is stuck. */
function healthNavAttention(agents: readonly ConsoleAgent[]): SidebarNavAttention | null {
  const byWord = new Map<string, number>();
  let count = 0;
  let crit = false;
  for (const agent of agents) {
    const health = agentHealth(agent);
    if (!health.problem) continue;
    count += 1;
    if (health.tone === "crit") crit = true;
    const word = health.word.toLowerCase();
    byWord.set(word, (byWord.get(word) || 0) + 1);
  }
  if (count === 0) return null;
  return {
    count,
    tone: crit ? "crit" : "warn",
    description: Array.from(byWord, ([word, n]) => `${n} ${word}`).join(", "),
  };
}

/**
 * The user's pinned agents: the per-user key; else, once, the pins kept
 * under the agent-list configuration namespace before pins moved, copied to
 * the per-user key; else the configured defaults.
 */
export function readSidebarPins(
  storage: ConsoleSidebarStorageLike | null | undefined,
  userKey: string,
  configurationKey: string,
  defaults: Iterable<string>,
): Set<string> {
  const stored = readSidebarStringSet(storage, userKey);
  if (stored) return stored;
  const earlier = readSidebarStringSet(storage, configurationKey);
  if (!earlier) return new Set(defaults);
  writeSidebarStringSet(storage, userKey, earlier);
  return earlier;
}

export const __sidebarTest = {
  isCommanderLike,
  isSpawnedDelegateLike,
  findSpawnHost,
  groupSidebarAgents,
  orderedSectionNames,
  configuredAgentSubgroup,
  configuredAgentBadges,
  sidebarAgentPinId,
  sidebarStorageKey,
  readSidebarStringSet,
  writeSidebarStringSet,
  readSidebarStringList,
  writeSidebarStringList,
  collapsedSectionsForStorage,
  collapsedSubgroupsForStorage,
  sidebarSubgroupStorageId,
  buildSidebarVirtualRows,
  buildStockSidebarNavigationModel,
  sidebarNavigationRows,
  visibleNavigationRows,
  sidebarNavigationModelFromRows,
  sidebarDragPreviewRows,
  sidebarVirtualOffsets,
  sidebarVisibleRange,
  applySidebarOrder,
  reorderSidebarOrder: reorderSidebarOrderWithNavigationModel,
  isAgentPinned,
  sidebarPinnedFamilyPinIds,
  pruneStaleSidebarStorage,
  safeConsoleHref,
  deriveStateAttr,
  sidebarAgentOrderKey,
  sidebarAgentContainer,
  sidebarAgentOrderAfterMove,
  sidebarStoredOrderKeys,
  sidebarCategorySequence,
  agentSubtreeEnd,
  compareAgentNames,
  compareBySidebarSort,
  sidebarAgentTitle,
  newestFrameTimes,
  agentLastActivity,
  agentRowStatus,
  agentDetailText,
  sidebarActivity,
  sidebarViewSummary,
  groupSidebarAgentsByMob,
  buildMobSidebarVirtualRows,
  logsErrorCount,
  FLAT_SECTION_NAME,
  FLAT_SECTION_KEY,
  SIDEBAR_AGENT_ORDER_STORAGE_PREFIX,
  SIDEBAR_VIEW_STORAGE_PREFIX,
  SIDEBAR_PINS_STORAGE_PREFIX,
  SIDEBAR_SECTION_ORDER_STORAGE_PREFIX,
  SIDEBAR_SUBGROUP_ORDER_STORAGE_PREFIX,
  SECTION_COLLAPSE_STORAGE_PREFIX,
  SUBGROUP_COLLAPSE_STORAGE_PREFIX,
};

/**
 * The lineage the topology read knows: each node identity's `spawned_by`.
 * The sidebar's live snapshot drops that label; `meta/topology/query` node
 * labels keep it.
 */
function topologyLineage(topologyQuery: unknown): Map<string, string> {
  const out = new Map<string, string>();
  if (!topologyQuery || typeof topologyQuery !== "object") return out;
  const nodes = (topologyQuery as { nodes?: unknown }).nodes;
  if (!Array.isArray(nodes)) return out;
  for (const node of nodes) {
    if (!node || typeof node !== "object") continue;
    const endpoint = (node as { endpoint?: { identity?: unknown } }).endpoint;
    const labels = (node as { labels?: Record<string, unknown> }).labels;
    const identity = typeof endpoint?.identity === "string" ? endpoint.identity.trim() : "";
    const spawnedBy = typeof labels?.spawned_by === "string" ? labels.spawned_by.trim() : "";
    if (identity && spawnedBy) out.set(identity, spawnedBy);
  }
  return out;
}

/**
 * The roster with the lineage the topology read knows (B14), so a spawned
 * helper lists under the agent that spawned it. An agent that names its
 * parent keeps its own label; with nothing to add the same array comes
 * back, so the sidebar's memo holds.
 */
export function sidebarAgentsWithLineage(agents: ConsoleAgent[], topologyQuery: unknown): ConsoleAgent[] {
  const lineage = topologyLineage(topologyQuery);
  if (lineage.size === 0) return agents;
  let changed = false;
  const out = agents.map((agent) => {
    if (agent.labels?.spawned_by) return agent;
    const spawnedBy = lineage.get(agent.identity) ?? lineage.get(agent.member_id);
    if (!spawnedBy) return agent;
    changed = true;
    return { ...agent, labels: { ...agent.labels, spawned_by: spawnedBy } };
  });
  return changed ? out : agents;
}

/** A wired peer is a fallback for older rosters. Mutual wiring (or a
 * circular parent report) must not leave a family with no root. Discard
 * only the links in the loop, keeping any actual children attached. */
function sidebarParents(agents: ConsoleAgent[]) {
  const host = agents.find(isCommanderLike) ?? null;
  const parentById = new Map<string, string>();
  for (const agent of agents) {
    const parent = findSpawnHost(agent, agents, host);
    if (parent) parentById.set(agent.member_id, parent.member_id);
  }
  // Each member has at most one parent. Visit each link once, skipping
  // chains already checked from a different starting member.
  const visitedFrom = new Map<string, string>();
  for (const start of parentById.keys()) {
    let id: string | undefined = start;
    while (id !== undefined && !visitedFrom.has(id)) {
      visitedFrom.set(id, start);
      id = parentById.get(id);
    }
    if (id === undefined || visitedFrom.get(id) !== start) continue;
    while (id !== undefined && parentById.has(id)) {
      const parent: string | undefined = parentById.get(id);
      parentById.delete(id);
      id = parent;
    }
  }
  return { host, parentById };
}

export function sidebarPinnedFamilyPinIds(agent: ConsoleAgent, agents: ConsoleAgent[]): Set<string> {
  const { parentById } = sidebarParents(agents);
  return familyPinIds(agent, agents.map(candidate => ({
    agent: candidate,
    parentMemberId: parentById.get(candidate.member_id),
  })));
}

// Build the child index only when a pin is toggled. Materializing a set
// for every possible target on each render costs quadratic space in a chain.
function familyPinIds(agent: ConsoleAgent, rows: Pick<AgentRow, "agent" | "parentMemberId">[]): Set<string> {
  const childrenById = new Map<string, ConsoleAgent[]>();
  for (const { agent: candidate, parentMemberId: parent } of rows) {
    if (!parent) continue;
    if (!childrenById.has(parent)) childrenById.set(parent, []);
    childrenById.get(parent)!.push(candidate);
  }
  const ids = new Set<string>();
  const pending = [agent];
  while (pending.length) {
    const current = pending.pop()!;
    ids.add(sidebarAgentPinId(current));
    ids.add(current.member_id);
    for (const child of childrenById.get(current.member_id) || []) pending.push(child);
  }
  return ids;
}

function configuredSelectors(config: ConsoleAgentListConfig | undefined, key: "group_by" | "subgroup_by"): string[] {
  return (config?.[key] || []).map((value) => value.trim()).filter(Boolean);
}

function configuredFieldValue(agent: ConsoleAgent, selector: string): string | null {
  return agentSelectorValue(agent, selector);
}

function firstConfiguredValue(agent: ConsoleAgent, selectors: string[]): string | null {
  for (const selector of selectors) {
    const value = configuredFieldValue(agent, selector);
    if (value) return value;
  }
  return null;
}

// Independent one-member lookup for checking the bulk roster projection.
function configuredAgentSubgroup(
  agent: ConsoleAgent,
  config: ConsoleAgentListConfig | undefined,
  parentById?: Map<string, string>,
  byId?: Map<string, ConsoleAgent>,
): string | null {
  const selectors = configuredSelectors(config, "subgroup_by");
  if (selectors.length === 0) return null;
  const chain: ConsoleAgent[] = [];
  let current: ConsoleAgent | undefined = agent;
  const seen = new Set<string>();
  while (current && !seen.has(current.member_id)) {
    seen.add(current.member_id);
    chain.push(current);
    if (!parentById || !byId) break;
    const parentId = parentById.get(current.member_id);
    if (!parentId) break;
    current = byId.get(parentId);
  }
  const searchOrder = chain.length > 1 ? [...chain].reverse() : chain;
  for (const candidate of searchOrder) {
    const value = firstConfiguredValue(candidate, selectors);
    if (value) return value;
  }
  return config?.fallback_subgroup?.trim() || null;
}

function configuredAgentBadges(agent: ConsoleAgent, config: ConsoleAgentListConfig | undefined): Array<{
  id: string;
  label: string;
  value: string;
  tone?: string;
}> {
  return (config?.badges || [])
    .map((badge) => {
      const value = configuredFieldValue(agent, badge.field || "");
      if (!badge.id || !badge.label || !value) return null;
      return {
        id: badge.id,
        label: badge.label,
        value,
        tone: badge.tone,
      };
    })
    .filter((badge): badge is { id: string; label: string; value: string; tone?: string } => Boolean(badge));
}

/** Filtering and grouping only remove links from the acyclic map built
 * by sidebarParents. Count each retained link once, even leaf first. */
function agentDepths(parentById: ReadonlyMap<string, string>): Map<string, number> {
  const depths = new Map<string, number>();
  const path: string[] = [];
  for (const id of parentById.keys()) {
    let current = id;
    while (!depths.has(current)) {
      const parent = parentById.get(current);
      if (parent === undefined) break;
      path.push(current);
      current = parent;
    }
    let depth = depths.get(current) ?? 0;
    while (path.length) depths.set(path.pop()!, ++depth);
  }
  return depths;
}

function compareRows(
  host: ConsoleAgent | null,
  orderSubgroups = false,
  order?: SidebarSortContext,
  defaultRank?: ReadonlyMap<string, number>,
) {
  return (a: AgentRow, b: AgentRow): number => {
    if (orderSubgroups && a.subgroup !== b.subgroup) {
      if (!a.subgroup) return 1;
      if (!b.subgroup) return -1;
      return compareDisplayNames(a.subgroup, b.subgroup);
    }
    const chosen = order ? compareBySidebarSort(order, a.agent, b.agent) : 0;
    if (chosen !== 0) return chosen;
    if (defaultRank) {
      const byDefault = (defaultRank.get(a.agent.member_id) ?? Number.MAX_SAFE_INTEGER)
        - (defaultRank.get(b.agent.member_id) ?? Number.MAX_SAFE_INTEGER);
      if (byDefault !== 0) return byDefault;
    }
    if (host) {
      if (a.agent.member_id === host.member_id) return -1;
      if (b.agent.member_id === host.member_id) return 1;
    }
    if (a.childOfHost !== b.childOfHost) return a.childOfHost ? -1 : 1;
    return compareDisplayNames(a.agent.label, b.agent.label);
  };
}

/** The key a manual order (like a pin) stores for an agent: its durable identity first. */
function sidebarAgentOrderKey(agent: ConsoleAgent): string {
  return sidebarAgentPinId(agent);
}

const AGENT_TITLES = new WeakMap<ConsoleAgent, { label: string; identity: string | undefined; title: string }>();

/** {@link agentDisplayTitle}, kept per agent object while its label and identity stay: sorts ask often. */
function sidebarAgentTitle(agent: ConsoleAgent): string {
  const known = AGENT_TITLES.get(agent);
  if (known && known.label === agent.label && known.identity === agent.identity) return known.title;
  const title = agentDisplayTitle(agent);
  AGENT_TITLES.set(agent, { label: agent.label, identity: agent.identity, title });
  return title;
}

function compareAgentNames(a: ConsoleAgent, b: ConsoleAgent): number {
  const byName = compareDisplayNames(sidebarAgentTitle(a), sidebarAgentTitle(b));
  if (byName !== 0) return byName;
  const aKey = sidebarAgentOrderKey(a);
  const bKey = sidebarAgentOrderKey(b);
  return aKey < bKey ? -1 : aKey > bKey ? 1 : 0;
}

function manualRank(order: SidebarSortContext, agent: ConsoleAgent): number | undefined {
  return order.rank.get(sidebarAgentOrderKey(agent)) ?? order.rank.get(agent.member_id);
}

/**
 * Compares two sibling agents under the chosen sort. Manual: agents in the
 * stored order come first, in that order, and two agents outside it compare
 * equal so the default rule places them (with nothing stored the roster
 * keeps its default order). Name: numeric, case-insensitive collation, then
 * the agent key. Last activity: newest first, unknown last, then by name.
 */
function compareBySidebarSort(order: SidebarSortContext, a: ConsoleAgent, b: ConsoleAgent): number {
  if (order.sortBy === "name") return compareAgentNames(a, b);
  if (order.sortBy === "activity") {
    const aAt = order.lastActivity(a);
    const bAt = order.lastActivity(b);
    if (aAt !== bAt) {
      if (aAt === undefined) return 1;
      if (bAt === undefined) return -1;
      return bAt - aAt;
    }
    return compareAgentNames(a, b);
  }
  if (!order.rank.size) return 0;
  const aRank = manualRank(order, a);
  const bRank = manualRank(order, b);
  if (aRank === bRank) return 0;
  if (aRank === undefined) return 1;
  if (bRank === undefined) return -1;
  return aRank - bRank;
}

/**
 * Frame sources that record an agent acting. History the console rebuilds
 * from a session and frames it synthesizes are stamped when it observes
 * them, not when the agent acted.
 */
const ACTING_FRAME_SOURCES: ReadonlySet<string> = new Set(["console_event", "send", "tool_application"]);
/** Live event kinds that record something done to an agent, not the agent acting. */
const NON_ACTING_FRAME_EVENTS: ReadonlySet<string> = new Set([
  "identity_respawned",
  "identity_retired",
  "identity_reset",
  "identity_deleted",
  "interaction_failed",
]);

/**
 * Whether a frame records its agent acting: the rule the server's
 * `last_activity_ms` follows. A frame that names no source still counts.
 */
function isActingFrame(frame: ConsoleFrame): boolean {
  if (frame.sourceKind !== undefined && !ACTING_FRAME_SOURCES.has(frame.sourceKind)) return false;
  return !NON_ACTING_FRAME_EVENTS.has(frame.event) && !frame.event.startsWith("memory.");
}

/** The newest time this console saw each identity act. */
function newestFrameTimes(frames: readonly ConsoleFrame[]): Map<string, number> {
  const newest = new Map<string, number>();
  for (const frame of frames) {
    const identity = frame.identity;
    const at = frame.timestampMs;
    if (!identity || typeof at !== "number" || !Number.isFinite(at) || !isActingFrame(frame)) continue;
    const known = newest.get(identity);
    if (known === undefined || at > known) newest.set(identity, at);
  }
  return newest;
}

/**
 * An agent's newest known activity: the roster's `last_activity_ms`, or a
 * newer frame this console saw since the roster was read.
 */
function agentLastActivity(agent: ConsoleAgent, frameTimes: ReadonlyMap<string, number>): number | undefined {
  const fromFrames = frameTimes.get(agent.identity || agent.member_id);
  const fromRoster = agent.last_activity_ms;
  if (fromRoster === undefined) return fromFrames;
  if (fromFrames === undefined) return fromRoster;
  return Math.max(fromRoster, fromFrames);
}

/**
 * What the roster's Show filter reads (A5): `working` by the one working
 * rule (exactly the rows whose mark pulses); `quiet` when the agent is not
 * working and its owner reports it (a response phase, null included, or its
 * progress); `unknown` when the owner reports nothing. A member state or
 * prose never makes an agent working.
 */
export type SidebarActivity = "working" | "quiet" | "unknown";

function sidebarActivity(agent: ConsoleAgent, openRun = false): SidebarActivity {
  if (isAgentWorking(agent, { openRun })) return "working";
  if (agent.response_phase !== undefined || agent.progress) return "quiet";
  return "unknown";
}

/** The tone of an agent's mark (A2.4): a health problem first, live while it works, else its health. */
function agentMarkTone(health: AgentHealth, working: boolean): AgentStatusTone {
  if (health.problem) return health.tone;
  return working ? "live" : health.tone;
}

/**
 * What the agent is doing, in the roster's words ("writing a reply",
 * "running a tool"), or its health when it is not well, has left or is not
 * observed; "idle" when its owner says so; empty when nothing is known. A
 * busy agent whose health cannot be read says what it is doing, never
 * "unknown".
 */
function agentStatusWords(agent: ConsoleAgent, health: AgentHealth, working: boolean): string {
  switch (health.kind) {
    case "retired":
    case "retiring":
    case "degraded":
    case "needs_repair":
    case "stalled":
    case "broken":
    case "unobserved":
      return health.word.toLowerCase();
    default:
      break;
  }
  if (working) {
    const phase = responsePhaseWords(agent.response_phase);
    if (phase) return phase;
    const inFlight = agent.progress?.in_flight_work ?? 0;
    return inFlight > 1 ? `working on ${inFlight} tasks` : "working";
  }
  if (agent.response_phase === null || agent.progress?.run_state === "idle") return "idle";
  return "";
}

/**
 * An agent row's status, read once: whether it works now (the live mark),
 * its health, the tone of its mark, and the second line's words: what the
 * agent is (its role, else its group) and what it is doing. When the row has
 * no role or group the status stands alone, capitalised. The identity is not
 * shown here; the row's tooltip and copy action carry it, and the last
 * activity time sits at the row's right.
 */
interface AgentRowStatus {
  working: boolean;
  health: AgentHealth;
  tone: AgentStatusTone;
  kind: string;
  status: string;
}

function agentRowStatus(agent: ConsoleAgent, openRun = false): AgentRowStatus {
  const working = isAgentWorking(agent, { openRun });
  const health = agentHealth(agent, { openRun });
  const kind = agentKindLabel(agent);
  const words = agentStatusWords(agent, health, working);
  return {
    working,
    health,
    tone: agentMarkTone(health, working),
    kind,
    status: kind || !words ? words : words[0]!.toUpperCase() + words.slice(1),
  };
}

function agentDetailText(agent: ConsoleAgent, openRun = false): string {
  const { kind, status } = agentRowStatus(agent, openRun);
  return [kind, status].filter(Boolean).join(" · ");
}

/** Include the section and subgroup visible in the roster. A worker's
 * raw group can differ from the section inherited from its parent. */
function sidebarSearchIndex(classified: SidebarClassification) {
  const index = new Map<string, string>();
  for (const [section, rows] of classified.rowsByBucket) {
    for (const { agent, subgroup } of rows) {
      index.set(agent.member_id, [sidebarAgentTitle(agent), agent.label, agent.identity, agent.member_id,
        agent.role, agent.group, agent.presentation_group, agent.labels?.console_group, agent.labels?.group, section, subgroup].join(" ").toLowerCase());
    }
  }
  return index;
}

/** The roster's Show filter: every agent, or one activity. Session state. */
type SidebarActivityFilter = "all" | SidebarActivity;

const ACTIVITY_SUMMARY_WORD: Readonly<Record<SidebarActivity, string>> = {
  working: "Working",
  quiet: "Quiet",
  unknown: "Status unknown",
};

/**
 * The parts of the roster view that differ from the default (All, grouped,
 * Manual, all mobs), in words and in the order the summary lists them (A5):
 * "Working", "Quiet" or "Status unknown"; the chosen mob's name; "By name"
 * or "By last activity"; "Ungrouped". Category and Mob are both ordinary
 * groupings: neither is listed, so a grouping kept from before a second mob
 * was listed never reads as a changed view. Empty for the default view.
 */
function sidebarViewSummary(
  activity: SidebarActivityFilter,
  view: ConsoleSidebarViewPreferences,
  chosenMobName?: string | null,
  type: AgentTypeFilter = "all",
): string[] {
  const parts: string[] = [];
  if (activity !== "all") parts.push(ACTIVITY_SUMMARY_WORD[activity]);
  if (type !== "all") parts.push(AGENT_TYPE_NAMES[type]);
  if (chosenMobName) parts.push(chosenMobName);
  if (view.sortBy === "name") parts.push("By name");
  else if (view.sortBy === "activity") parts.push("By last activity");
  if (view.groupBy === "none") parts.push("Ungrouped");
  return parts;
}

/** "1 agent", "17 agents": the roster mast's count. */
function agentCountText(count: number): string {
  return `${count.toLocaleString()} ${count === 1 ? "agent" : "agents"}`;
}

/** Failures the console saw after `sinceMs` (crit and not plumbing): the Logs entry's badge. */
function logsErrorCount(frames: readonly ConsoleFrame[], sinceMs: number): number {
  let count = 0;
  for (const frame of frames) {
    const at = frame.timestampMs;
    if (typeof at !== "number" || !Number.isFinite(at) || at <= sinceMs) continue;
    const classified = classifyFrame(frame);
    if (!classified.internal && classified.severity === "crit") count += 1;
  }
  return count;
}

/** Consume the local sorted roots as a stack, visiting each family in sibling order. */
function rowsInPreorder(roots: AgentRow[], byParent: Map<string, AgentRow[]>): AgentRow[] {
  const ordered: AgentRow[] = [];
  const pending = roots.reverse();
  while (pending.length) {
    const row = pending.pop()!;
    ordered.push(row);
    const children = byParent.get(row.agent.member_id);
    if (children) {
      for (let i = children.length - 1; i >= 0; i--) pending.push(children[i]!);
    }
  }
  return ordered;
}

function orderRowsPreorder(
  rows: AgentRow[],
  parentById: Map<string, string>,
  host: ConsoleAgent | null,
  orderSubgroups = false,
  order?: SidebarSortContext,
  defaultRank?: ReadonlyMap<string, number>,
): AgentRow[] {
  const sortRows = compareRows(host, orderSubgroups, order, defaultRank);
  // Without parent links the sorted roots are already in preorder.
  // Keep the classification intact for later sorts and filters.
  if (!parentById.size) return rows.slice().sort(sortRows);
  const byParent = new Map<string, AgentRow[]>();
  const rowById = new Map(rows.map((row) => [row.agent.member_id, row]));
  const roots: AgentRow[] = [];
  for (const row of rows) {
    const parentId = parentById.get(row.agent.member_id);
    if (parentId && rowById.has(parentId)) {
      if (!byParent.has(parentId)) byParent.set(parentId, []);
      byParent.get(parentId)!.push(row);
    } else {
      roots.push(row);
    }
  }
  roots.sort(sortRows);
  for (const children of byParent.values()) children.sort(sortRows);

  return rowsInPreorder(roots, byParent);
}

function orderRowsPreorderByIndex(
  rows: AgentRow[],
  orderIndex: Map<string, number>,
  order?: SidebarSortContext,
): AgentRow[] {
  const byParent = new Map<string, AgentRow[]>();
  const rowById = new Map(rows.map((row) => [row.agent.member_id, row]));
  const roots: AgentRow[] = [];
  for (const row of rows) {
    const parentId = row.parentMemberId || undefined;
    if (parentId && rowById.has(parentId)) {
      if (!byParent.has(parentId)) byParent.set(parentId, []);
      byParent.get(parentId)!.push(row);
    } else {
      roots.push(row);
    }
  }
  const sortByExistingOrder = (a: AgentRow, b: AgentRow) => {
    const chosen = order ? compareBySidebarSort(order, a.agent, b.agent) : 0;
    if (chosen !== 0) return chosen;
    return (orderIndex.get(a.agent.member_id) ?? Number.MAX_SAFE_INTEGER)
      - (orderIndex.get(b.agent.member_id) ?? Number.MAX_SAFE_INTEGER);
  };
  roots.sort(sortByExistingOrder);
  for (const children of byParent.values()) children.sort(sortByExistingOrder);

  return rowsInPreorder(roots, byParent);
}

interface SidebarGroupingOptions {
  /** One list instead of categories: every agent in one section, no subgroups. */
  flat?: boolean;
  order?: SidebarSortContext;
  /** The stored category and subgroup orders, which the flat list's default follows. */
  sectionOrder?: string[];
  subgroupOrder?: string[];
}

/** The roster's agents placed in their sections and under their parents, not yet ordered. */
interface SidebarClassification {
  rowsByBucket: Map<string, AgentRow[]>;
  parentById: Map<string, string>;
  host: ConsoleAgent | null;
  orderSubgroups: boolean;
}

function classifySidebarAgents(
  agents: ConsoleAgent[],
  config?: ConsoleAgentListConfig,
): SidebarClassification {
  const rowsByBucket = new Map<string, AgentRow[]>();
  const { host, parentById } = sidebarParents(agents);
  const byId = parentById.size ? new Map(agents.map((a) => [a.member_id, a])) : null;
  const sections = agentSectionRuleFor(config);
  const parentOf = (memberId: string) => {
    const parentId = parentById.get(memberId);
    return parentId ? byId?.get(parentId) : undefined;
  };
  const subgroupSelectors = configuredSelectors(config, "subgroup_by");
  const fallbackSubgroup = subgroupSelectors.length ? config?.fallback_subgroup?.trim() || null : null;
  // sidebarParents has removed cycles. Inherit the first group and subgroup
  // matches independently, leaving each fallback open to a descendant match.
  const placements = parentById.size
    ? new Map<ConsoleAgent, { key: string; depth: number; matched: boolean; subgroup: string | null }>()
    : null;
  const placementOf = (agent: ConsoleAgent) => {
    if (!placements) {
      return { key: sections.sectionOf([agent]), depth: 0, subgroup: firstConfiguredValue(agent, subgroupSelectors) };
    }
    const path: ConsoleAgent[] = [];
    let current = agent;
    while (!placements.has(current)) {
      const parent = parentOf(current.member_id);
      if (!parent) {
        const selected = sections.selectedGroup(current);
        placements.set(current, {
          key: selected ?? sections.sectionOf([current]),
          depth: 0,
          matched: selected !== null,
          subgroup: firstConfiguredValue(current, subgroupSelectors),
        });
        break;
      }
      path.push(current);
      current = parent;
    }
    let placement = placements.get(current)!;
    while (path.length) {
      const child = path.pop()!;
      const selected = placement.matched ? placement.key : sections.selectedGroup(child);
      placement = {
        key: selected ?? placement.key,
        depth: placement.depth + 1,
        matched: selected !== null,
        subgroup: placement.subgroup ?? firstConfiguredValue(child, subgroupSelectors),
      };
      placements.set(child, placement);
    }
    return placement;
  };
  for (const a of agents) {
    const childOfHost = parentById.has(a.member_id);
    const { key, depth, subgroup } = placementOf(a);
    if (!rowsByBucket.has(key)) rowsByBucket.set(key, []);
    rowsByBucket.get(key)!.push({
      agent: a,
      childOfHost,
      depth,
      parentMemberId: parentById.get(a.member_id) || null,
      subgroup: subgroup ?? fallbackSubgroup,
    });
  }
  return {
    rowsByBucket,
    parentById,
    host,
    orderSubgroups: subgroupSelectors.length > 0,
  };
}

/** Filter the rows, never the source of the family relationships. A
 * hidden parent leaves its child at the top level of the same section. */
function visibleSidebarAgents(classified: SidebarClassification, agents: ConsoleAgent[]): SidebarClassification {
  const visible = new Set(agents.map(agent => agent.member_id));
  const parentById = new Map<string, string>();
  for (const [id, parent] of classified.parentById) {
    if (visible.has(id) && visible.has(parent)) parentById.set(id, parent);
  }
  const depths = agentDepths(parentById);
  const rowsByBucket = new Map<string, AgentRow[]>();
  for (const [section, rows] of classified.rowsByBucket) {
    const matches: AgentRow[] = [];
    for (const row of rows) {
      if (!visible.has(row.agent.member_id)) continue;
      const depth = depths.get(row.agent.member_id) ?? 0;
      matches.push(depth === row.depth ? row : {
        ...row,
        depth,
        childOfHost: depth > 0,
        parentMemberId: parentById.get(row.agent.member_id) ?? null,
      });
    }
    if (matches.length) rowsByBucket.set(section, matches);
  }
  return { ...classified, parentById, rowsByBucket };
}

/** The flat list's classification: every agent in one section, without subgroups, nested as before. */
function flattenSidebarClassification(classified: SidebarClassification): SidebarClassification {
  const rows = Array.from(classified.rowsByBucket.values()).flat().map((row) => ({ ...row, subgroup: null }));
  return {
    rowsByBucket: rows.length > 0 ? new Map([[FLAT_SECTION_NAME, rows]]) : new Map(),
    parentById: classified.parentById,
    host: classified.host,
    orderSubgroups: false,
  };
}

/**
 * Orders each section's rows as a preorder tree under the chosen sort. Kept
 * apart from the classification, which walks the whole roster for every
 * agent, so a re-sort (a new last activity, a manual move) stays cheap.
 */
function orderSidebarGroups(
  classified: SidebarClassification,
  order?: SidebarSortContext,
  defaultRank?: ReadonlyMap<string, number>,
): Map<string, AgentRow[]> {
  const grouped = new Map<string, AgentRow[]>();
  for (const [key, rows] of classified.rowsByBucket.entries()) {
    grouped.set(
      key,
      orderRowsPreorder(rows, classified.parentById, classified.host, classified.orderSubgroups, order, defaultRank),
    );
  }
  return grouped;
}

/**
 * The category view's agents in the order it lists them: its sections in
 * their order, each section's subgroups in theirs, a pinned agent at its
 * place in its category. With nothing stored this is the flat list's order
 * too, and a move lists every agent in it first, so either view's first
 * move stores the same list and the other view keeps its order apart from
 * the moved agent.
 */
function sidebarCategorySequence(
  grouped: Map<string, AgentRow[]>,
  config?: ConsoleAgentListConfig,
  sectionOrder?: string[],
  subgroupOrder?: string[],
): AgentRow[] {
  return applySidebarOrder(orderedSectionNames(grouped, config), sectionOrder)
    .flatMap((bucket) => orderRowsBySubgroupOrder(grouped.get(bucket) || [], bucket, subgroupOrder));
}

/** The flat list, ordered by the chosen sort and, where it leaves two agents equal, by the category order. */
function orderFlatSidebarGroup(
  classified: SidebarClassification,
  categorySequence: AgentRow[],
  order?: SidebarSortContext,
): Map<string, AgentRow[]> {
  const defaultRank = new Map(categorySequence.map((row, index) => [row.agent.member_id, index] as const));
  return orderSidebarGroups(flattenSidebarClassification(classified), order, defaultRank);
}

function groupSidebarAgents(
  filtered: ConsoleAgent[],
  config?: ConsoleAgentListConfig,
  options: SidebarGroupingOptions = {},
): Map<string, AgentRow[]> {
  const classified = classifySidebarAgents(filtered, config);
  const grouped = orderSidebarGroups(classified, options.order);
  if (options.flat !== true) return grouped;
  const sequence = sidebarCategorySequence(grouped, config, options.sectionOrder, options.subgroupOrder);
  return orderFlatSidebarGroup(classified, sequence, options.order);
}

function orderedSectionNames(grouped: Map<string, AgentRow[]>, config?: ConsoleAgentListConfig): string[] {
  const names = Array.from(new Set([
    ...Array.from(grouped.keys()),
    ...(config?.sections || []).map((section) => section.name).filter(Boolean),
  ]));
  const configuredOrder = (config?.section_order || []).map((value) => value.trim()).filter(Boolean);
  const order = configuredOrder.length > 0 ? configuredOrder : SECTION_ORDER;
  const rank = new Map(order.map((name, index) => [name.toLowerCase(), index] as const));
  return names.sort((a, b) => {
    const ar = rank.get(a.toLowerCase()) ?? Number.MAX_SAFE_INTEGER;
    const br = rank.get(b.toLowerCase()) ?? Number.MAX_SAFE_INTEGER;
    if (ar !== br) return ar - br;
    return compareDisplayNames(a, b);
  });
}

function indexSidebarSections(config?: ConsoleAgentListConfig) {
  const byName = new Map<string, ConsoleAgentSectionConfig>();
  for (const section of config?.sections || []) {
    const name = section.name?.toLowerCase();
    // The first case-insensitive match supplies the placeholder.
    if (name !== undefined && !byName.has(name)) byName.set(name, section);
  }
  return byName;
}

// Recheck storage after mounting and on scope changes, but keep the
// memoized sort and navigation when the same keys come back in order.
function reuseSidebarKeys<T extends string[] | Set<string>>(next: T) {
  return (current: T): T => {
    const previous = current.values();
    for (const key of next) {
      if (previous.next().value !== key) return next;
    }
    return previous.next().done ? current : next;
  };
}

function defaultCollapsedSections(config?: ConsoleAgentListConfig): Set<string> {
  return new Set((config?.sections || [])
    .filter((section) => section.collapsed === true)
    .map((section) => section.name));
}

function collapsedSectionsForStorage(
  config: ConsoleAgentListConfig | undefined,
  storageKey: string,
  storage: ConsoleSidebarStorageLike | null | undefined = localSidebarStorage(),
): Set<string> {
  return readSidebarStringSet(storage, storageKey) ?? defaultCollapsedSections(config);
}

function collapsedSubgroupsForStorage(
  storageKey: string,
  storage: ConsoleSidebarStorageLike | null | undefined = localSidebarStorage(),
): Set<string> {
  return readSidebarStringSet(storage, storageKey) ?? new Set();
}

function sidebarSubgroupStorageId(bucket: string, subgroup: string): string {
  return JSON.stringify([bucket, subgroup]);
}

function sidebarSubgroupStorageLabel(storageKey: string): string {
  try {
    const parsed = JSON.parse(storageKey) as unknown;
    if (Array.isArray(parsed) && typeof parsed[1] === "string" && parsed[1].trim()) {
      return parsed[1];
    }
  } catch {
    // Fall through to the raw key when reading legacy or externally-written preferences.
  }
  return storageKey;
}

export type SidebarDropPosition = ConsoleSidebarDropPosition;

function reorderSidebarOrderWithNavigationModel(
  baseOrder: string[],
  draggedId: string,
  target: string,
  where: SidebarDropPosition,
  inputSource: "keyboard" | "pointer",
): string[] {
  const allowed = new Set(baseOrder);
  const result = applyConsoleNavigationReorderIntent({
    orientation: "vertical",
    nodes: baseOrder.map((id) => ({
      type: "item" as const,
      id,
      label: id,
    })),
    order: { orderedNodeIds: baseOrder },
  }, {
    id: draggedId,
    targetId: target,
    position: where,
    scope: "siblings",
    inputSource,
  });
  return result.model.order.orderedNodeIds.filter((id) => allowed.has(id));
}

/**
 * The stored order with each agent's key brought up to date: an agent
 * stored by its member id before it had an identity keeps that place under
 * its identity key, so listing it again does not move it to the end.
 */
function sidebarStoredOrderKeys(stored: readonly string[], agents: readonly ConsoleAgent[]): string[] {
  const storedKeys = new Set(stored);
  const renamed = new Map<string, string>();
  for (const agent of agents) {
    const key = sidebarAgentOrderKey(agent);
    if (key !== agent.member_id && storedKeys.has(agent.member_id) && !storedKeys.has(key)) {
      renamed.set(agent.member_id, key);
    }
  }
  return renamed.size === 0 ? [...stored] : stored.map((key) => renamed.get(key) ?? key);
}

/**
 * The stored manual order after moving `dragged` before or after `target`
 * among `siblings` (the keys of one container, in shown order). Every agent
 * is listed first, those not yet stored in the category order (`present`,
 * the keys of {@link sidebarCategorySequence}), so the first move fixes that
 * order for every agent in both views. Only the dragged key then moves, so
 * a move changes the order of only the pairs that include the moved agent,
 * in either view. `null` when nothing moves.
 */
function sidebarAgentOrderAfterMove(args: {
  stored: readonly string[];
  agents: readonly ConsoleAgent[];
  present: readonly string[];
  siblings: readonly string[];
  dragged: string;
  target: string;
  where: SidebarDropPosition;
  inputSource: "keyboard" | "pointer";
}): string[] | null {
  const siblings = [...args.siblings];
  const moved = reorderSidebarOrderWithNavigationModel(siblings, args.dragged, args.target, args.where, args.inputSource);
  if (moved.length !== siblings.length || moved.every((key, index) => key === siblings[index])) return null;
  const listed = listConsoleSidebarAgentOrder(sidebarStoredOrderKeys(args.stored, args.agents), args.present);
  return capConsoleSidebarAgentOrder(moveConsoleSidebarOrderKey(listed, args.dragged, moved), new Set(args.present));
}

function collectPinnedRows(rows: AgentRow[], pinnedAgentIds: Set<string> | undefined): Set<string> {
  const pinned = new Set<string>();
  if (!pinnedAgentIds || pinnedAgentIds.size === 0) return pinned;

  const rowById = new Map(rows.map((row) => [row.agent.member_id, row]));
  const childrenById = new Map<string, AgentRow[]>();
  for (const row of rows) {
    if (!row.parentMemberId) continue;
    if (!childrenById.has(row.parentMemberId)) childrenById.set(row.parentMemberId, []);
    childrenById.get(row.parentMemberId)!.push(row);
  }

  // Track the ancestor walk by row, so even repeated member ids
  // with different parents follow each chain once.
  const visited = new Set<AgentRow>();
  for (const row of rows) {
    if (!isAgentPinned(row.agent, pinnedAgentIds)) continue;
    let current: AgentRow | undefined = row;
    while (current && !visited.has(current)) {
      visited.add(current);
      pinned.add(current.agent.member_id);
      current = current.parentMemberId ? rowById.get(current.parentMemberId) : undefined;
    }
    const pending = [row];
    while (pending.length) {
      for (const child of childrenById.get(pending.pop()!.agent.member_id) || []) {
        if (pinned.has(child.agent.member_id)) continue;
        pinned.add(child.agent.member_id);
        pending.push(child);
      }
    }
  }
  return pinned;
}

function orderRowsBySubgroupOrder(rows: AgentRow[], bucket: string, subgroupOrder: string[] | undefined): AgentRow[] {
  if (rows.length <= 1) return rows;
  const orderIndex = new Map<string, number>();
  const subgroups = new Set<string>();
  let hasParent = false;
  for (const [index, row] of rows.entries()) {
    orderIndex.set(row.agent.member_id, index);
    if (row.subgroup) subgroups.add(row.subgroup);
    if (row.parentMemberId) hasParent = true;
  }
  // Without families or subgroups, only duplicate member ids can change order.
  if (!hasParent && !subgroups.size && orderIndex.size === rows.length) return rows;

  // Saved keys include the section. Translate once per subgroup so the
  // sort can compare its ranks without serializing keys for every pair.
  const subgroupRank = new Map<string, number>();
  if (subgroupOrder?.length) {
    const byId = new Map(Array.from(subgroups, name => [sidebarSubgroupStorageId(bucket, name), name] as const));
    for (const id of applySidebarOrder([...byId.keys()], subgroupOrder)) subgroupRank.set(byId.get(id)!, subgroupRank.size);
  } else {
    for (const name of subgroups) subgroupRank.set(name, subgroupRank.size);
  }
  const byParent = new Map<string, AgentRow[]>();
  const roots: AgentRow[] = [];
  for (const row of rows) {
    const parentId = row.parentMemberId || undefined;
    if (parentId && orderIndex.has(parentId)) {
      if (!byParent.has(parentId)) byParent.set(parentId, []);
      byParent.get(parentId)!.push(row);
    } else {
      roots.push(row);
    }
  }
  const sortBySubgroup = (a: AgentRow, b: AgentRow) => {
    const ar = a.subgroup ? subgroupRank.get(a.subgroup)! : Number.MAX_SAFE_INTEGER;
    const br = b.subgroup ? subgroupRank.get(b.subgroup)! : Number.MAX_SAFE_INTEGER;
    if (ar !== br) return ar - br;
    return (orderIndex.get(a.agent.member_id) ?? 0) - (orderIndex.get(b.agent.member_id) ?? 0);
  };
  roots.sort(sortBySubgroup);
  for (const children of byParent.values()) children.sort((a, b) =>
    (orderIndex.get(a.agent.member_id) ?? 0) - (orderIndex.get(b.agent.member_id) ?? 0),
  );

  return rowsInPreorder(roots, byParent);
}

/** The siblings an agent row can trade places with: same section, subgroup and parent. */
function sidebarAgentContainer(bucket: string, subgroup: string | null, parentMemberId: string | null): string {
  return JSON.stringify([bucket, subgroup, parentMemberId]);
}

// Adjacent siblings share their drag container. Reuse just the previous
// key within this section, and index parents only when a child needs it.
// Membership includes pinned parents even when their rows moved to Pinned.
function sectionContainer(bucket: string, members: AgentRow[]) {
  let ids: Set<string> | undefined;
  let lastParent: string | null = null;
  let lastSubgroup: string | null = null;
  let key: string | undefined;
  return (row: AgentRow, subgroup: string | null) => {
    const id = row.parentMemberId;
    if (id && !ids) ids = new Set(members.map(member => member.agent.member_id));
    const parent = id && ids?.has(id) ? id : null;
    if (key === undefined || parent !== lastParent || subgroup !== lastSubgroup) {
      key = sidebarAgentContainer(bucket, subgroup, parent);
      lastParent = parent;
      lastSubgroup = subgroup;
    }
    return key;
  };
}

function buildSidebarVirtualRows(args: {
  sectionNames: string[];
  grouped: Map<string, AgentRow[]>;
  grouping?: ConsoleAgentListConfig;
  collapsedSections: Set<string>;
  collapsedSubgroups: Set<string>;
  pinnedAgentIds?: Set<string>;
  sectionOrder?: string[];
  subgroupOrder?: string[];
  searchActive?: boolean;
  /** One list ([`groupSidebarAgents`] with `flat`): no category or subgroup headers. */
  flat?: boolean;
  order?: SidebarSortContext;
}): SidebarVirtualRow[] {
  const rows: SidebarVirtualRow[] = [];
  const flat = args.flat === true;
  const orderedSections = flat ? args.sectionNames : applySidebarOrder(args.sectionNames, args.sectionOrder);
  const baseRows = args.pinnedAgentIds?.size
    ? orderedSections.flatMap((bucket) => args.grouped.get(bucket) || [])
    : [];
  const pinnedRowIds = collectPinnedRows(baseRows, args.pinnedAgentIds);
  if (pinnedRowIds.size > 0) {
    const pinnedRows = orderRowsPreorderByIndex(
      baseRows.filter((row) => pinnedRowIds.has(row.agent.member_id)),
      new Map(baseRows.map((row, index) => [row.agent.member_id, index] as const)),
      args.order,
    );
    const collapsedPinned = args.searchActive ? false : args.collapsedSections.has(PINNED_SECTION_NAME);
    rows.push({
      kind: "section",
      key: PINNED_SECTION_KEY,
      bucket: PINNED_SECTION_NAME,
      count: pinnedRows.length,
      collapsed: collapsedPinned,
      pinned: true,
      reorderable: false,
    });
    if (!collapsedPinned) {
      for (const row of pinnedRows) {
        const parent = row.parentMemberId && pinnedRowIds.has(row.parentMemberId) ? row.parentMemberId : null;
        rows.push({
          kind: "agent",
          key: `agent:${PINNED_SECTION_NAME}:${row.agent.member_id}`,
          bucket: PINNED_SECTION_NAME,
          row,
          container: sidebarAgentContainer(PINNED_SECTION_NAME, null, parent),
        });
      }
    }
  }

  const orderSubgroups = !flat && configuredSelectors(args.grouping, "subgroup_by").length > 0;
  // Only empty categories need the configured placeholder, including
  // categories whose members have all moved to Pinned.
  let sections: Map<string, ConsoleAgentSectionConfig> | undefined;
  for (const bucket of orderedSections) {
    const all = args.grouped.get(bucket) || [];
    const list = pinnedRowIds.size ? all.filter((row) => !pinnedRowIds.has(row.agent.member_id)) : all;
    let sectionConfig: ConsoleAgentSectionConfig | null = null;
    if (!list.length) {
      if (flat) continue;
      sections ??= indexSidebarSections(args.grouping);
      sectionConfig = sections.get(bucket.toLowerCase()) ?? null;
      if (!sectionConfig) continue;
    }
    if (flat) {
      // A flat roster has no category headers; its one header only
      // separates it from the Pinned section above.
      let collapsedFlat = false;
      if (pinnedRowIds.size > 0) {
        // Its collapse state has a key of its own, so a configured category
        // of the same name keeps its own.
        collapsedFlat = args.searchActive ? false : args.collapsedSections.has(FLAT_SECTION_KEY);
        rows.push({
          kind: "section",
          key: FLAT_SECTION_KEY,
          bucket: FLAT_SECTION_NAME,
          count: list.length,
          collapsed: collapsedFlat,
          reorderable: false,
          collapseKey: FLAT_SECTION_KEY,
        });
      }
      if (collapsedFlat) continue;
    } else {
      const collapsedSection = args.searchActive ? false : args.collapsedSections.has(bucket);
      rows.push({
        kind: "section",
        key: `section:${bucket}`,
        bucket,
        count: list.length,
        collapsed: collapsedSection,
        reorderable: true,
      });
      if (collapsedSection) continue;
      if (list.length === 0) {
        rows.push({
          kind: "empty",
          key: `empty:${bucket}`,
          bucket,
          sectionConfig,
        });
        continue;
      }
    }

    const orderedList = orderRowsBySubgroupOrder(list, bucket, args.subgroupOrder);
    const container = sectionContainer(bucket, all);
    const subgroupCounts = new Map<string, number>();
    if (orderSubgroups) {
      for (const row of orderedList) {
        if (row.subgroup) subgroupCounts.set(row.subgroup, (subgroupCounts.get(row.subgroup) || 0) + 1);
      }
    }
    const showSubgroups = subgroupCounts.size > (args.grouping?.collapse_single_subgroup === false ? 0 : 1);

    let lastSubgroup: string | null = null;
    let currentSubgroupCollapsed = false;
    for (const row of orderedList) {
      if (showSubgroups && !row.subgroup) {
        lastSubgroup = null;
        currentSubgroupCollapsed = false;
      }
      if (showSubgroups && row.subgroup && row.subgroup !== lastSubgroup) {
        lastSubgroup = row.subgroup;
        const storageKey = sidebarSubgroupStorageId(bucket, row.subgroup);
        currentSubgroupCollapsed = args.searchActive ? false : args.collapsedSubgroups.has(storageKey);
        rows.push({
          kind: "subgroup",
          key: `subgroup:${bucket}:${row.subgroup}`,
          bucket,
          label: row.subgroup,
          count: subgroupCounts.get(row.subgroup) || 0,
          collapsed: currentSubgroupCollapsed,
          storageKey,
          reorderable: true,
        });
      }
      if (currentSubgroupCollapsed) continue;
      rows.push({
        kind: "agent",
        key: `agent:${row.agent.member_id}`,
        bucket,
        row,
        container: container(row, orderSubgroups ? row.subgroup ?? null : null),
      });
    }
  }
  return rows;
}

/** The key a mob's rows, and its collapse state, are kept under. */
function sidebarMobBucket(mobId: string): string {
  return `mob:${mobId}`;
}

/**
 * The roster's agents by mob, each mob's rows a preorder tree of spawners
 * inside the mob, under the chosen sort. An agent whose spawner is a member
 * of another mob starts a tree of its own in its mob: the mob itself is
 * nested under the spawner's mob. A row whose mob the tree does not list is
 * the console's own mob's ({@link listedMobOf}).
 */
function groupSidebarAgentsByMob(
  classified: SidebarClassification,
  tree: readonly ConsoleMobNode[],
  primaryMobId: string | undefined,
  order?: SidebarSortContext,
  defaultRank?: ReadonlyMap<string, number>,
): Map<string, AgentRow[]> {
  const listed = new Set(tree.map((mob) => mob.mobId));
  const fallback = tree[0]?.mobId ?? "";
  const rows = Array.from(classified.rowsByBucket.values()).flat();
  const mobOf = new Map<string, string>();
  for (const row of rows) {
    mobOf.set(row.agent.member_id, listedMobOf(row.agent, listed, primaryMobId) ?? fallback);
  }
  const parentById = new Map<string, string>();
  for (const [child, parent] of classified.parentById) {
    if (mobOf.get(child) === mobOf.get(parent)) parentById.set(child, parent);
  }
  const depths = agentDepths(parentById);
  const byMob = new Map<string, AgentRow[]>();
  for (const row of rows) {
    const bucket = sidebarMobBucket(mobOf.get(row.agent.member_id) ?? fallback);
    const list = byMob.get(bucket) || [];
    list.push({
      ...row,
      subgroup: null,
      childOfHost: parentById.has(row.agent.member_id),
      depth: depths.get(row.agent.member_id) ?? 0,
      parentMemberId: parentById.get(row.agent.member_id) || null,
    });
    byMob.set(bucket, list);
  }
  const grouped = new Map<string, AgentRow[]>();
  for (const [bucket, list] of byMob) {
    grouped.set(bucket, orderRowsPreorder(list, parentById, classified.host, false, order, defaultRank));
  }
  return grouped;
}

/**
 * The roster grouped by mob: Pinned first, then each mob of `tree` in tree
 * order, its header and then its agents, with the mobs nested under it after
 * them. A collapsed mob hides its agents and its nested mobs. While a search
 * or the Show filter is on, only mobs with an agent shown are listed, with
 * the mobs they are nested under; otherwise every mob of the tree is, an
 * empty one too.
 */
function buildMobSidebarVirtualRows(args: {
  tree: readonly ConsoleMobNode[];
  grouped: Map<string, AgentRow[]>;
  collapsedSections: Set<string>;
  pinnedAgentIds?: Set<string>;
  searchActive?: boolean;
  order?: SidebarSortContext;
}): SidebarVirtualRow[] {
  const rows: SidebarVirtualRow[] = [];
  const baseRows = args.pinnedAgentIds?.size
    ? args.tree.flatMap((mob) => args.grouped.get(sidebarMobBucket(mob.mobId)) || [])
    : [];
  const pinnedRowIds = collectPinnedRows(baseRows, args.pinnedAgentIds);
  if (pinnedRowIds.size > 0) {
    const pinnedRows = orderRowsPreorderByIndex(
      baseRows.filter((row) => pinnedRowIds.has(row.agent.member_id)),
      new Map(baseRows.map((row, index) => [row.agent.member_id, index] as const)),
      args.order,
    );
    const collapsedPinned = args.searchActive ? false : args.collapsedSections.has(PINNED_SECTION_NAME);
    rows.push({
      kind: "section",
      key: PINNED_SECTION_KEY,
      bucket: PINNED_SECTION_NAME,
      count: pinnedRows.length,
      collapsed: collapsedPinned,
      pinned: true,
      reorderable: false,
    });
    if (!collapsedPinned) {
      for (const row of pinnedRows) {
        const parent = row.parentMemberId && pinnedRowIds.has(row.parentMemberId) ? row.parentMemberId : null;
        rows.push({
          kind: "agent",
          key: `agent:${PINNED_SECTION_NAME}:${row.agent.member_id}`,
          bucket: PINNED_SECTION_NAME,
          row,
          container: sidebarAgentContainer(PINNED_SECTION_NAME, null, parent),
        });
      }
    }
  }

  // Without a filter every listed mob is eligible, including empty ones.
  // For matches sharing an ancestor, its path is already marked.
  const shown = args.searchActive ? new Set<string>() : null;
  if (shown) {
    const parentOf = new Map(args.tree.map((mob) => [mob.mobId, mob.parentMobId] as const));
    for (const mob of args.tree) {
      if (!args.grouped.get(sidebarMobBucket(mob.mobId))?.length) continue;
      let current: string | null | undefined = mob.mobId;
      while (current && !shown.has(current) && parentOf.has(current)) {
        shown.add(current);
        current = parentOf.get(current);
      }
    }
  }
  const baseDepth = args.tree.reduce((least, mob) => Math.min(least, mob.depth), Number.POSITIVE_INFINITY);
  let hiddenBelow: number | null = null;
  for (const mob of args.tree) {
    if (hiddenBelow !== null) {
      if (mob.depth > hiddenBelow) continue;
      hiddenBelow = null;
    }
    if (!mob.mobId || (shown && !shown.has(mob.mobId))) continue;
    const bucket = sidebarMobBucket(mob.mobId);
    const all = args.grouped.get(bucket) || [];
    const list = pinnedRowIds.size ? all.filter((row) => !pinnedRowIds.has(row.agent.member_id)) : all;
    const collapsed = args.searchActive ? false : args.collapsedSections.has(bucket);
    rows.push({
      kind: "section",
      key: `section:${bucket}`,
      bucket,
      count: list.length,
      collapsed,
      reorderable: false,
      collapseKey: bucket,
      mob: {
        node: mob,
        depth: Number.isFinite(baseDepth) ? mob.depth - baseDepth : 0,
      },
    });
    if (collapsed) {
      hiddenBelow = mob.depth;
      continue;
    }
    const container = sectionContainer(bucket, all);
    for (const row of list) {
      rows.push({
        kind: "agent",
        key: `agent:${row.agent.member_id}`,
        bucket,
        row,
        container: container(row, null),
      });
    }
  }
  return rows;
}

function sidebarNavigationLabel(row: SidebarVirtualRow): string {
  switch (row.kind) {
    case "section":
      return row.mob ? mobFullName(row.mob.node) : row.bucket;
    case "subgroup":
      return row.label;
    case "empty":
      return row.sectionConfig?.empty_title || row.sectionConfig?.empty_text || "No agents";
    case "agent":
      return sidebarAgentTitle(row.row.agent);
  }
}

function sidebarNavigationNodeForRow(row: SidebarVirtualRow): SidebarNavigationNode {
  const base = {
    id: row.key,
    label: sidebarNavigationLabel(row),
    target: row,
  };
  if (row.kind === "section" || row.kind === "subgroup") {
    return {
      ...base,
      type: "group",
      expanded: !row.collapsed,
      children: [],
    };
  }
  return {
    ...base,
    type: "item",
  };
}

function sidebarNavigationModelFromRows(rows: SidebarVirtualRow[]): SidebarNavigationModel {
  const nodes: SidebarNavigationNode[] = [];
  let currentSection: SidebarNavigationNode | null = null;
  let currentSubgroup: SidebarNavigationNode | null = null;
  for (const row of rows) {
    const node = sidebarNavigationNodeForRow(row);
    if (row.kind === "section") {
      nodes.push(node);
      currentSection = node;
      currentSubgroup = null;
      continue;
    }
    if (row.kind === "subgroup") {
      if (currentSection?.type === "group") {
        currentSection.children.push(node);
      } else {
        nodes.push(node);
      }
      currentSubgroup = node;
      continue;
    }
    const belongsToCurrentSubgroup = row.kind === "agent"
      && Boolean(row.row.subgroup)
      && currentSubgroup?.type === "group"
      && currentSubgroup.target?.kind === "subgroup"
      && currentSubgroup.target.bucket === row.bucket
      && currentSubgroup.target.label === row.row.subgroup;
    const parent = belongsToCurrentSubgroup
      ? currentSubgroup
      : currentSection?.type === "group"
        ? currentSection
        : null;
    if (parent) {
      parent.children.push(node);
    } else {
      nodes.push(node);
    }
  }
  return normalizeConsoleNavigationModel({
    orientation: "vertical",
    nodes,
    order: { orderedNodeIds: [] },
  });
}

function buildStockSidebarNavigationModel(args: Parameters<typeof buildSidebarVirtualRows>[0]): SidebarNavigationModel {
  return sidebarNavigationModelFromRows(buildSidebarVirtualRows(args));
}

function sidebarNavigationRows(model: SidebarNavigationModel): SidebarVirtualRow[] {
  // sidebarNavigationModelFromRows has already normalized this tree.
  const rows: SidebarVirtualRow[] = [];
  const visit = (node: SidebarNavigationNode): void => {
    if (node.target) rows.push(node.target);
    if (node.type !== "group" || !node.expanded) return;
    for (const child of node.children) visit(child);
  };
  for (const node of model.nodes) visit(node);
  return rows;
}

/**
 * Both row builders already emit navigation preorder, omitting the children
 * of collapsed groups. With unique keys and nonempty labels the model returns
 * exactly these rows. Agent titles always have a fallback, so leave them
 * to the visible window unless a sort or search needs them earlier.
 */
function visibleNavigationRows(rows: SidebarVirtualRow[]): SidebarVirtualRow[] {
  const seen = new Set<string>();
  for (const row of rows) {
    if (!row.key || seen.has(row.key) || (row.kind !== "agent" && !sidebarNavigationLabel(row))) {
      // Normalization can drop a whole group, including its children.
      return sidebarNavigationRows(sidebarNavigationModelFromRows(rows));
    }
    seen.add(row.key);
  }
  return rows;
}

function deriveStateAttr(agent: ConsoleAgent): "active" | "degraded" | "retired" {
  const state = (agent.state || "").toLowerCase();
  if (isAgentRetired(agent)) return "retired";
  const degraded = agent.labels?.console_degraded === "true" ||
                   state.includes("degrade") ||
                   state === "needs_repair" ||
                   state === "broken";
  if (degraded) return "degraded";
  return "active";
}

/** The row sparkline's window: the last 15 minutes, a bar a minute. */
const ROW_SPARK_BINS = 15;
const ROW_SPARK_BIN_MS = 60_000;

/** An agent's activity in the last 15 minutes, a count a minute, from the activity ledger. */
function agentActivitySeries(ledger: ActivityLedgerReader, identity: string, nowMs: number): number[] {
  return ledger.series(identity, "events", { bins: ROW_SPARK_BINS, binMs: ROW_SPARK_BIN_MS, endMs: nowMs });
}

function activitySeriesLabel(values: readonly number[]): string {
  const total = values.reduce((sum, value) => sum + value, 0);
  if (total === 0) return "No activity in the last 15 minutes";
  return `${total} ${total === 1 ? "event" : "events"} in the last 15 minutes`;
}

function virtualRowHeight(row: SidebarVirtualRow, density: SidebarDensity = "comfortable"): number {
  if (row.kind === "agent" && density === "compact") return SIDEBAR_COMPACT_AGENT_ROW_HEIGHT;
  return SIDEBAR_ROW_HEIGHT[row.kind];
}

/** The index of the last row of the agent row at `index` and its visible descendants. */
function agentSubtreeEnd(rows: SidebarVirtualRow[], index: number): number {
  const start = rows[index];
  if (!start || start.kind !== "agent") return index;
  const inSubtree = new Set([start.row.agent.member_id]);
  let end = index;
  for (let next = index + 1; next < rows.length; next += 1) {
    const row = rows[next]!;
    if (row.kind !== "agent" || row.bucket !== start.bucket) break;
    const parent = row.row.parentMemberId;
    if (!parent || !inSubtree.has(parent)) break;
    inSubtree.add(row.row.agent.member_id);
    end = next;
  }
  return end;
}

function agentOrderRowIndex(rows: SidebarVirtualRow[], item: SidebarOrderItem): number {
  return rows.findIndex((row) => row.kind === "agent"
    && row.container === item.container
    && sidebarAgentOrderKey(row.row.agent) === item.id);
}

function sidebarDragPreviewRows(
  rows: SidebarVirtualRow[],
  item: SidebarOrderItem | null,
): SidebarVirtualRow[] {
  if (!item) return [];
  if (item.kind === "agent") {
    const start = agentOrderRowIndex(rows, item);
    return start < 0 ? [] : rows.slice(start, agentSubtreeEnd(rows, start) + 1);
  }
  const start = rows.findIndex((row) => {
    if (item.kind === "section") return row.kind === "section" && row.bucket === item.id;
    return row.kind === "subgroup" && row.storageKey === item.id && row.bucket === item.bucket;
  });
  if (start < 0) return [];
  const out: SidebarVirtualRow[] = [];
  for (let index = start; index < rows.length; index += 1) {
    const row = rows[index];
    if (index > start) {
      if (item.kind === "section" && row.kind === "section") break;
      if (item.kind === "subgroup" && (row.kind === "section" || row.kind === "subgroup")) break;
    }
    out.push(row);
  }
  return out;
}

function renderSidebarDragPreviewRows(rows: SidebarVirtualRow[]): React.JSX.Element[] {
  return rows.map((row) => {
    if (row.kind === "section") {
      return (
        <div
          className="sidebar__drag-preview-section"
          key={`preview:${row.key}`}
          data-pinned={row.pinned ? "true" : undefined}
        >
          <span className="sidebar__sec-label">{row.bucket}</span>
          <span className="sidebar__sec-spacer" />
          <span className="sidebar__sec-count">{row.count}</span>
        </div>
      );
    }
    if (row.kind === "subgroup") {
      return (
        <div className="sidebar__drag-preview-subgroup" key={`preview:${row.key}`}>
          <span>{row.label}</span>
          <span className="sidebar__sec-spacer" />
          <span className="sidebar__sec-count">{row.count}</span>
        </div>
      );
    }
    if (row.kind === "empty") {
      return (
        <div className="sidebar__drag-preview-empty" key={`preview:${row.key}`}>
          {row.sectionConfig?.empty_title || row.sectionConfig?.empty_text || "No agents"}
        </div>
      );
    }
    return (
      <div
        className={`sidebar__drag-preview-agent ${row.row.childOfHost ? "sidebar__drag-preview-agent--child" : ""}`}
        data-depth={row.row.childOfHost ? String(Math.min(row.row.depth, 3)) : undefined}
        key={`preview:${row.key}`}
      >
        <StatusMark tone={agentRowStatus(row.row.agent).tone} className="agent__mark" />
        <span className="sidebar__drag-preview-agent-body">
          <span className="agent__name"><NumberedName>{sidebarAgentTitle(row.row.agent)}</NumberedName></span>
          {agentKindLabel(row.row.agent) ? <span className="agent__detail">{agentKindLabel(row.row.agent)}</span> : null}
        </span>
      </div>
    );
  });
}

// Mark only the vertical runs that reach another visible child. The
// three bits correspond to the three indentation guides. Work from the
// complete displayed order so a clipped virtual window keeps its lines.
function sidebarBranches(rows: SidebarVirtualRow[]): Uint8Array {
  const lines = new Uint8Array(rows.length);
  const lastChild = new Map<string, number>();
  for (let i = rows.length - 1; i >= 0; i--) {
    const entry = rows[i]!;
    if (entry.kind !== "agent") {
      lastChild.clear();
      continue;
    }
    const { agent, depth, parentMemberId } = entry.row;
    const end = lastChild.get(agent.member_id);
    if (end !== undefined && depth < 3) {
      // The siblings and their descendants are contiguous. Each row
      // belongs to at most three such runs, including its own children.
      for (let j = i; j < end; j++) lines[j] = lines[j]! | (1 << depth);
      lastChild.delete(agent.member_id);
    }
    if (parentMemberId && depth <= 3 && !lastChild.has(parentMemberId)) lastChild.set(parentMemberId, i);
  }
  return lines;
}

function sidebarVirtualOffsets(
  rows: SidebarVirtualRow[],
  density: SidebarDensity = "comfortable",
): { offsets: number[]; total: number } {
  const offsets: number[] = [];
  let total = 0;
  for (const row of rows) {
    offsets.push(total);
    total += virtualRowHeight(row, density);
  }
  return { offsets, total };
}

function sidebarVisibleRange(args: {
  rowCount: number;
  offsets: number[];
  total: number;
  scrollTop: number;
  listHeight: number;
}): { start: number; end: number } {
  if (args.rowCount === 0) return { start: 0, end: 0 };
  const startNeedle = Math.max(0, args.scrollTop - SIDEBAR_OVERSCAN_PX);
  const endNeedle = Math.min(args.total, args.scrollTop + Math.max(1, args.listHeight) + SIDEBAR_OVERSCAN_PX);
  const start = Math.max(0, lowerBound(args.offsets, startNeedle) - 1);
  const end = Math.min(args.rowCount, lowerBound(args.offsets, endNeedle) + 1);
  return { start, end };
}

function pendingOrderFocusMatchesRow(pending: PendingOrderFocus, row: SidebarVirtualRow): boolean {
  if (pending.kind === "pin") return row.kind === "agent" && row.row.agent.member_id === pending.id;
  if (pending.kind === "section") {
    return row.kind === "section" && row.bucket === pending.id;
  }
  if (pending.kind === "agent") {
    return row.kind === "agent"
      && row.container === pending.container
      && sidebarAgentOrderKey(row.row.agent) === pending.id;
  }
  return row.kind === "subgroup"
    && row.storageKey === pending.id
    && row.bucket === pending.bucket;
}

function pendingOrderFocusMatchesElement(pending: SidebarOrderItem, element: HTMLElement): boolean {
  if (element.dataset.sidebarOrderKind !== pending.kind) return false;
  if (element.dataset.sidebarOrderId !== pending.id) return false;
  if (pending.kind === "subgroup" && element.dataset.sidebarOrderBucket !== pending.bucket) return false;
  if (pending.kind === "agent" && element.dataset.sidebarOrderContainer !== pending.container) return false;
  return true;
}

function useRosterSize<T extends HTMLElement>(collapsed: boolean): [React.RefObject<T>, number, boolean] {
  const ref = React.useRef<T>(null);
  const [height, setHeight] = React.useState(0);
  const [shortActions, setShortActions] = React.useState(false);
  React.useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return undefined;
    const touch = window.matchMedia?.("(pointer: coarse)");
    // The usual touch buttons take two columns. Collapse them before
    // they crowd out worker names, without rendering on each drag pixel.
    const measure = (width: number, height: number) => {
      setHeight(height);
      if (width > 0) setShortActions(width < (touch?.matches ? 272 : 206));
    };
    const update = () => measure(element.clientWidth, element.clientHeight);
    update();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(([entry]) => {
      if (entry?.contentRect) measure(entry.contentRect.width, entry.contentRect.height);
      else update();
    });
    if (observer) observer.observe(element);
    else window.addEventListener("resize", update);
    touch?.addEventListener?.("change", update);
    return () => {
      observer?.disconnect();
      window.removeEventListener("resize", update);
      touch?.removeEventListener?.("change", update);
    };
  }, [collapsed]);
  return [ref, height, shortActions];
}

/** An agent row's part in manual ordering: its container, and the handlers when it can move. */
interface AgentRowReorder {
  container: string;
  /** Manual sort, no search or filter, and a sibling to trade places with. */
  enabled: boolean;
  dragging: boolean;
  dragOver?: SidebarDropPosition;
  onGripPointerDown: (event: React.PointerEvent<HTMLElement>) => void;
  /** Handles Alt+ArrowUp and Alt+ArrowDown; returns whether it did. */
  onKeyDown: (event: React.KeyboardEvent<HTMLElement>) => boolean;
}

interface AgentRowRender {
  row: AgentRow;
  selectedMemberId: string;
  grouping: ConsoleAgentListConfig | undefined;
  pinnedAgentIds: Set<string> | undefined;
  onSelect: (agent: ConsoleAgent) => void;
  onTogglePinnedAgent: ((agent: ConsoleAgent) => void) | undefined;
  lastActivityMs?: number;
  /** What the agent did in the last 15 minutes, a count a minute (the activity ledger). */
  activity: readonly number[];
  status: AgentRowStatus;
  reorder?: AgentRowReorder;
  shortActions: boolean;
  branches: number;
}

/** Keep Copy and Pin reachable in very narrow rosters. */
function AgentActionsMenu({ id, title, identity, pinned, toggle }: {
  id: string;
  title: string;
  identity: string;
  pinned: boolean;
  toggle?: () => void;
}) {
  const [result, setResult] = React.useState<boolean | null>(null);
  React.useEffect(() => {
    if (result === null) return;
    const timer = window.setTimeout(() => setResult(null), 1600);
    return () => window.clearTimeout(timer);
  }, [result]);
  return (
    <>
      <OverflowMenu
        label={`Actions for ${title}`}
        glyph={result === null ? "ellipsis" : result ? "check" : "warning"}
        quiet
        triggerClassName="agent__more"
        triggerTestId={`sidebar-agent-menu:${id}`}
        items={[
          toggle && { kind: "item", id: "pin", label: pinned ? "Unpin agent" : "Pin agent", onSelect: toggle },
          { kind: "item", id: "copy", label: "Copy identity", glyph: "copy",
            onSelect: () => { void copyTextToClipboard(identity).then(setResult, () => setResult(false)); } },
        ]}
      />
      <span className="cc-visually-hidden" role="status">
        {result === null ? "" : result ? "Identity copied" : "Could not copy identity"}
      </span>
    </>
  );
}

function renderAgentRow({
  row,
  selectedMemberId,
  grouping,
  pinnedAgentIds,
  onSelect,
  onTogglePinnedAgent,
  lastActivityMs,
  activity,
  status,
  reorder,
  shortActions,
  branches,
}: AgentRowRender): React.JSX.Element {
  const { agent, childOfHost, depth } = row;
  const stateAttr = deriveStateAttr(agent);
  const identity = agent.identity || agent.member_id;
  const inbox = inboxCount(agent);
  const recent = !shortActions && activity.some(value => value > 0);
  const unread = inbox > 0 ? (
    <span className="agent__inbox" title={`${inbox} unread`}>
      <span aria-hidden="true">{inbox > 999 ? "999+" : inbox}</span>
      <span className="cc-visually-hidden">{inbox} unread</span>
    </span>
  ) : null;
  const badges = configuredAgentBadges(agent, grouping);
  const pinned = isAgentPinned(agent, pinnedAgentIds);
  // The name for people; the raw identity is the tooltip and the copy action.
  const title = sidebarAgentTitle(agent);
  const movable = reorder?.enabled === true;
  // The row is a role="button"; its pin and copy actions sit beside it in a
  // wrapper that shares its grid (a subgrid), never inside it.
  return (
    <div
      className={`agent-row ${childOfHost ? "agent-row--child" : ""}`}
      data-depth={childOfHost ? String(Math.min(depth, 3)) : undefined}
    >
      <div
        className={`agent ${childOfHost ? "agent--child" : ""} ${agent.member_id === selectedMemberId ? "is-active" : ""}`}
        data-state={stateAttr}
        data-health={status.health.kind}
        data-live={status.working ? "true" : undefined}
        data-child-of-host={childOfHost ? "true" : undefined}
        data-side-chat={agent.side_chat_of ? "true" : undefined}
        data-depth={childOfHost ? String(Math.min(depth, 3)) : undefined}
        aria-current={agent.member_id === selectedMemberId ? "true" : undefined}
        data-testid={`sidebar-agent:${agent.member_id}`}
        data-sidebar-order-kind={movable ? "agent" : undefined}
        data-sidebar-order-id={movable ? sidebarAgentOrderKey(agent) : undefined}
        data-sidebar-order-container={movable ? reorder?.container : undefined}
        data-drag-over={reorder?.dragOver}
        data-dragging={reorder?.dragging ? "true" : undefined}
        aria-keyshortcuts={movable ? "Alt+ArrowUp Alt+ArrowDown" : undefined}
        title={`Identity: ${identity}`}
        onClick={() => onSelect(agent)}
        onKeyDown={(event) => {
          if (event.target !== event.currentTarget) return;
          if (reorder?.onKeyDown(event)) return;
          if (event.key === "Enter" || event.key === " ") {
            event.preventDefault();
            onSelect(agent);
          }
        }}
        role="button"
        tabIndex={0}
      >
        {movable ? (
          <span
            className="agent__grip"
            aria-hidden="true"
            title="Drag to reorder. Alt+Up and Alt+Down move the focused agent."
            data-testid={`sidebar-agent-grip:${agent.member_id}`}
            onPointerDown={reorder?.onGripPointerDown}
            onClick={(event) => event.stopPropagation()}
          />
        ) : null}
        {reorder?.dragOver ? <span className="agent__drop-line" data-where={reorder.dragOver} aria-hidden="true" /> : null}
        {/* Tone and shape; the words are the detail line's. */}
        {branches ? [0, 1, 2].map(level => branches & (1 << level) ? (
          <span key={level} className="agent__branch" aria-hidden="true"
            data-level={level} data-start={level === depth || undefined} />
        ) : null) : null}
        <StatusMark tone={status.tone} className="agent__mark" testId={`sidebar-agent-mark:${agent.member_id}`} />
        <span className="agent__body">
          <span className="agent__title-line">
            <span className="agent__name" title={title}><NumberedName>{title}</NumberedName></span>
            {badges.length > 0 || agent.side_chat_of ? (
              <span className="agent__badges">
                {agent.side_chat_of ? (
                  // A chat glyph in a small pill; the words are its tooltip
                  // and its text for assistive tech, so the name keeps the room.
                  <span
                    className="agent__badge agent__badge--icon"
                    data-tone="neutral"
                    data-testid={`sidebar-side-chat:${agent.member_id}`}
                    title={`Side chat of ${agent.side_chat_of}`}
                  >
                    <Icon name="i-chat" className="agent__badge-icon" />
                    <span className="cc-visually-hidden">Side chat</span>
                  </span>
                ) : null}
                {badges.map((badge) => (
                  <span
                    className="agent__badge"
                    data-tone={badge.tone || "neutral"}
                    key={badge.id}
                    title={`${badge.label}: ${badge.value}`}
                  >
                    <span>{badge.label}</span>
                    <strong>{badge.value}</strong>
                  </span>
                ))}
              </span>
            ) : null}
          </span>
          {status.kind || status.status ? (
            // The kind gives way first, so the status always shows in a narrow roster.
            <span className="agent__detail" data-testid={`sidebar-agent-detail:${agent.member_id}`}>
              {status.kind ? <span className="agent__detail-kind" title={status.kind}>{status.kind}</span> : null}
              {/* Outside the kind, so truncating the kind never hides it. */}
              {status.kind && status.status ? <span className="agent__detail-separator"> · </span> : null}
              {status.status ? <span className="agent__detail-status">{status.status}</span> : null}
            </span>
          ) : null}
        </span>
        {!shortActions && (recent || unread || lastActivityMs !== undefined) ? (
          <span className="agent__meta">
            {recent ? (
              <span className="agent__spark">
                <Sparkline
                  values={activity}
                  kind="bars"
                  width={42}
                  height={12}
                  live={status.working}
                  label={activitySeriesLabel(activity)}
                />
              </span>
            ) : null}
            {inbox > 0 || lastActivityMs !== undefined ? (
              <span className="agent__meta-line">
                {unread}
                {lastActivityMs !== undefined ? <RelativeTime value={lastActivityMs} className="agent__time" /> : null}
              </span>
            ) : null}
          </span>
        ) : null}
      </div>
      {shortActions ? (
        <span className="agent__actions agent__actions--menu" data-pinned={pinned || undefined}>
          {unread}
          <AgentActionsMenu
            id={agent.member_id}
            title={title}
            identity={identity}
            pinned={pinned}
            toggle={onTogglePinnedAgent ? () => onTogglePinnedAgent(agent) : undefined}
          />
        </span>
      ) : (
        <span className="agent__actions">
          <span
            className="agent__copy"
            data-testid={`sidebar-agent-copy-identity:${agent.member_id}`}
            onClick={(event) => event.stopPropagation()}
          >
            <CopyButton
              text={identity}
              label={`Copy the identity of ${title}`}
              copiedLabel="Identity copied"
            />
          </span>
          {onTogglePinnedAgent ? (
            <button
              type="button"
              className="agent__pin"
              data-active={pinned ? "true" : undefined}
              aria-label={pinned ? `Unpin ${title}` : `Pin ${title}`}
              aria-pressed={pinned}
              title={pinned ? "Unpin agent" : "Pin agent"}
              data-testid={`sidebar-agent-pin:${agent.member_id}`}
              onClick={(event) => {
                event.preventDefault();
                event.stopPropagation();
                onTogglePinnedAgent(agent);
              }}
            >
              <Icon name="i-pin" className="agent__pin-icon" />
            </button>
          ) : null}
        </span>
      )}
    </div>
  );
}

function inboxCount(agent: ConsoleAgent): number {
  const n = Number(agent.labels?.console_inbox_count ?? 0);
  return Number.isFinite(n) ? n : 0;
}

/**
 * Whether the ledger saw the agent's run start and not end. Read only where
 * the working rule uses it: the owner reports no phase and no idle run.
 */
function agentOpenRun(ledger: ActivityLedgerReader | null, agent: ConsoleAgent): boolean {
  if (!ledger || agent.response_phase !== undefined || agent.progress?.run_state === "idle") return false;
  return ledger.hasOpenRun(agent.identity || agent.member_id);
}

function navItemProps(active: boolean) {
  return {
    className: active ? "sidebar__navitem is-active" : "sidebar__navitem",
    "aria-current": active ? "true" as const : undefined,
  };
}

/** Direction buttons appear only when some views are out of sight. Keep
 * scrolling local to the Workbench, including on a touch-sized sidebar. */
function WorkbenchScroll({ listRef, toggleRef, count }: {
  listRef: React.RefObject<HTMLDivElement | null>;
  toggleRef: React.RefObject<HTMLButtonElement | null>;
  count: number;
}) {
  const pager = React.useRef<HTMLDivElement>(null);
  const [edges, setEdges] = React.useState({ up: false, down: false });
  React.useEffect(() => {
    const list = listRef.current;
    if (!list) return;
    const update = () => {
      const up = list.scrollTop > 1;
      const down = list.scrollHeight - list.scrollTop - list.clientHeight > 1;
      if (!up && !down && pager.current?.contains(document.activeElement)) {
        toggleRef.current?.focus({ preventScroll: true });
      }
      setEdges(prev => up === prev.up && down === prev.down ? prev : { up, down });
    };
    update();
    const observer = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(update);
    observer?.observe(list);
    list.addEventListener("scroll", update, { passive: true });
    return () => {
      observer?.disconnect();
      list.removeEventListener("scroll", update);
    };
  }, [listRef, toggleRef, count]);
  if (!edges.up && !edges.down) return null;
  const page = (direction: 1 | -1) => {
    const list = listRef.current;
    if (list) list.scrollTop += direction * list.clientHeight;
  };
  return (
    <div className="sidebar__nav-pager" ref={pager}>
      <IconButton quiet size="sm" label="Previous Workbench views" glyph="arrow-right"
        aria-disabled={!edges.up} onClick={() => { if (edges.up) page(-1); }} />
      <IconButton quiet size="sm" label="Next Workbench views" glyph="arrow-right"
        aria-disabled={!edges.down} onClick={() => { if (edges.down) page(1); }} />
    </div>
  );
}

/** The Workbench stays a list of ordinary links and buttons. Arrow keys
 * also move in the direction of the rows (two columns in a phone drawer). */
function moveWorkbenchFocus(event: React.KeyboardEvent<HTMLDivElement>) {
  if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || event.defaultPrevented) return;
  if (!["Home", "End", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight"].includes(event.key)) return;
  const list = event.currentTarget;
  const items = Array.from(list.querySelectorAll<HTMLElement>(".sidebar__navitem"));
  const index = items.indexOf(event.target as HTMLElement);
  if (index < 0) return;
  const columns = getComputedStyle(list).display === "grid" ? 2 : 1;
  let next = index;
  switch (event.key) {
    case "Home": next = 0; break;
    case "End": next = items.length - 1; break;
    case "ArrowUp": next -= columns; break;
    case "ArrowDown": next = Math.min(index + columns, items.length - 1); break;
    case "ArrowLeft": if (columns === 1) return; next--; break;
    case "ArrowRight": if (columns === 1) return; next++; break;
  }
  event.preventDefault();
  items[next]?.focus();
}

/// Memoised: the app root re-renders on every coalesced frame flush and on
/// each debounced draft publish, and the props here are stable references
/// (see ConsoleApp), so unchanged input skips the whole subtree.
export const Sidebar = React.memo(function Sidebar({
  agents,
  selectedMemberId,
  recentActivity,
  collapsed,
  onExpand,
  inactive,
  visibleControls,
  customButtons,
  customPanels = [],
  onOpenCustomPanel,
  grouping,
  storageNamespace,
  preferenceScope,
  pinnedAgentIds,
  onSelect,
  onTogglePinnedAgent,
  onOpenControl,
  onOpenOperatorPanel,
  approvals,
  onOpenApproval,
  hostAttentionCount = 0,
  attentionReplyCount = 0,
  mobs,
  primaryMobId,
  selectedMobId = null,
  onSelectMob,
  onOpenMob,
  wakingMobIds,
  mobsLoaded,
  mobOrdinals,
  questionSetCount = 0,
  questionSetStatus,
  alertCount = 0,
  density = "comfortable",
  activeControl = null,
  activeCustomPanelId,
  activeOperatorPanelId,
  openControls,
  navAttention,
}: SidebarProps): React.JSX.Element {
  countRender("Sidebar");
  const [q, setQ] = React.useState("");
  const [activityFilter, setActivityFilter] = React.useState<SidebarActivityFilter>("all");
  const [typeFilter, setTypeFilter] = React.useState<AgentTypeFilter>("all");
  const [viewMenuOpen, setViewMenuOpen] = React.useState(false);
  const viewTriggerRef = React.useRef<HTMLButtonElement | null>(null);
  const searchRef = React.useRef<HTMLInputElement | null>(null);
  const viewMenuId = `${React.useId()}-roster-view`;
  const [draggingOrder, setDraggingOrder] = React.useState<SidebarOrderItem | null>(null);
  const [dragOverOrder, setDragOverOrder] = React.useState<SidebarDragOver | null>(null);
  const [dragPreview, setDragPreview] = React.useState<SidebarDragPreview | null>(null);
  const [orderAnnouncement, setOrderAnnouncement] = React.useState("");
  const pendingOrderFocusRef = React.useRef<PendingOrderFocus | null>(null);
  const draggingOrderRef = React.useRef<SidebarOrderItem | null>(null);
  const pointerDragRef = React.useRef<(SidebarOrderItem & {
    startX: number;
    startY: number;
    lastX: number;
    lastY: number;
    previewWidth: number;
    moved: boolean;
    over: { id: string; bucket?: string; where: SidebarDropPosition } | null;
  }) | null>(null);
  const suppressOrderClickRef = React.useRef(false);
  const virtualRowsRef = React.useRef<SidebarVirtualRow[]>([]);
  React.useEffect(() => {
    draggingOrderRef.current = draggingOrder;
  }, [draggingOrder]);
  // Computed once; URL-driven config doesn't change without a reload.
  const navKinds = React.useMemo(() => workbenchNavKinds(visibleControls), [visibleControls]);

  // Per-user preferences: the roster view and the manual agent order. Their
  // keys take the principal scope, so an agent-list configuration edit
  // leaves them as they are.
  const preferenceNamespace = preferenceScope ?? storageNamespace;
  const viewStorageKey = React.useMemo(
    () => sidebarStorageKey(SIDEBAR_VIEW_STORAGE_PREFIX, preferenceNamespace),
    [preferenceNamespace],
  );
  const agentOrderStorageKey = React.useMemo(
    () => sidebarStorageKey(SIDEBAR_AGENT_ORDER_STORAGE_PREFIX, preferenceNamespace),
    [preferenceNamespace],
  );
  // The mobs the console lists, as a tree, each named for people: by the
  // member that created it when the roster lists that member, by its id's
  // words, never by its id. With more than one the roster can group by mob.
  const ownMobOrdinals = React.useRef<Map<string, number> | null>(null);
  if (!ownMobOrdinals.current) ownMobOrdinals.current = new Map();
  const ordinals = mobOrdinals ?? ownMobOrdinals.current;
  const mobTree = React.useMemo(
    () => consoleMobTree(mobs, primaryMobId, {
      creatorName: mobCreatorNamer(agents, nestedMobIdsOfMembers(agents)),
      ordinals,
    }),
    [agents, mobs, ordinals, primaryMobId],
  );
  const multipleMobs = mobTree.length > 1;
  // The default grouping is decided once, by the first mob list the roster
  // is given: Mob when it lists several mobs, Category otherwise. A mob that
  // appears or goes away later leaves the grouping as it is, so the roster
  // never re-groups itself under the person; Mob is then offered in the
  // view options.
  const mobListLoaded = mobsLoaded ?? (mobs !== undefined || agents.length > 0);
  const startedWithMobs = React.useRef<boolean | null>(null);
  if (startedWithMobs.current === null && mobListLoaded) startedWithMobs.current = multipleMobs;
  const [pickedMobGrouping, setPickedMobGrouping] = React.useState(false);
  const defaultGroupBy: ConsoleSidebarViewPreferences["groupBy"] = startedWithMobs.current ? "mob" : DEFAULT_CONSOLE_SIDEBAR_VIEW.groupBy;
  const defaultView = React.useMemo<ConsoleSidebarViewPreferences>(
    () => ({ ...DEFAULT_CONSOLE_SIDEBAR_VIEW, groupBy: defaultGroupBy }),
    [defaultGroupBy],
  );
  const [storedView, setStoredView] = React.useState<ConsoleSidebarViewPreferences | null>(
    () => readConsoleSidebarView(localSidebarStorage(), viewStorageKey),
  );
  React.useEffect(() => {
    setStoredView(readConsoleSidebarView(localSidebarStorage(), viewStorageKey));
  }, [viewStorageKey]);
  // The roster is grouped by mob when that is the grouping and the console
  // listed several mobs when the roster started, or the person picked Mob
  // since. A Mob grouping kept from an earlier visit reads as Category on a
  // console that started with one mob.
  const chosenView = storedView ?? defaultView;
  const byMob = chosenView.groupBy === "mob"
    && mobTree.length > 0
    && (startedWithMobs.current === true || pickedMobGrouping);
  const view = React.useMemo<ConsoleSidebarViewPreferences>(
    () => (chosenView.groupBy === "mob" && !byMob ? { ...chosenView, groupBy: "category" } : chosenView),
    [byMob, chosenView],
  );
  const [agentOrder, setAgentOrder] = React.useState<string[]>(
    () => readSidebarStringList(localSidebarStorage(), agentOrderStorageKey) || [],
  );
  React.useEffect(() => {
    setAgentOrder(reuseSidebarKeys(readSidebarStringList(localSidebarStorage(), agentOrderStorageKey) || []));
  }, [agentOrderStorageKey]);
  // Another tab of this console reordered agents or changed the view.
  React.useEffect(() => {
    if (typeof window === "undefined") return undefined;
    const onStorage = (event: StorageEvent) => {
      if (event.key === agentOrderStorageKey) {
        setAgentOrder(reuseSidebarKeys(readSidebarStringList(localSidebarStorage(), agentOrderStorageKey) || []));
      } else if (event.key === viewStorageKey) {
        setStoredView(readConsoleSidebarView(localSidebarStorage(), viewStorageKey));
      }
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, [agentOrderStorageKey, viewStorageKey]);
  const updateView = React.useCallback((patch: Partial<ConsoleSidebarViewPreferences>) => {
    setStoredView((current) => {
      const next = { ...(current ?? defaultView), ...patch };
      writeConsoleSidebarView(localSidebarStorage(), viewStorageKey, next);
      return next;
    });
  }, [defaultView, viewStorageKey]);
  // A Mob grouping kept in storage is dropped once the console is seen to
  // list one mob: it would otherwise come back with the next second mob.
  const storedMobGroupingGone = mobListLoaded
    && storedView?.groupBy === "mob"
    && startedWithMobs.current === false
    && !pickedMobGrouping;
  React.useEffect(() => {
    if (storedMobGroupingGone) updateView({ groupBy: "category" });
  }, [storedMobGroupingGone, updateView]);

  // The mob choice: one mob with the mobs nested under it, or all mobs. It
  // applies while the console lists several mobs; a chosen mob the console
  // does not list reads as all mobs.
  const chosenMobIds = React.useMemo(() => {
    if (!multipleMobs) return null;
    const ids = mobAndNestedIds(mobTree, selectedMobId);
    return ids.size > 0 ? ids : null;
  }, [mobTree, multipleMobs, selectedMobId]);
  const chosenMob = chosenMobIds ? mobTree.find((mob) => mob.mobId === selectedMobId) ?? null : null;
  const chosenMobTree = React.useMemo(
    () => (chosenMobIds ? mobTree.filter((mob) => chosenMobIds.has(mob.mobId)) : mobTree),
    [chosenMobIds, mobTree],
  );

  // The roster view (A5): Show is session state; Group by and Sort by
  // persist, and so does the mob choice, which the console keeps.
  const viewSummary = sidebarViewSummary(activityFilter, view, chosenMob ? mobFullName(chosenMob) : null, typeFilter);
  const viewIsDefault = viewSummary.length === 0;
  // The reset undoes what the summary lists: the filter, the mob choice, the
  // sort and an ungrouped list. A Category or Mob grouping stays.
  const resetView = React.useCallback(() => {
    setActivityFilter("all");
    setTypeFilter("all");
    updateView({ sortBy: defaultView.sortBy, groupBy: view.groupBy === "none" ? defaultView.groupBy : view.groupBy });
    if (selectedMobId) onSelectMob?.(null);
  }, [defaultView, onSelectMob, selectedMobId, updateView, view.groupBy]);

  // The activity ledger: each row's 15-minute sparkline and the runs it saw
  // open. Its clock moves every minute, so the sparklines slide while
  // nothing happens.
  const ledger = useActivityLedger({ tickMs: 60_000, paused: collapsed });
  const frameTimes = React.useMemo(
    () => collapsed ? EMPTY_ACTIVITY : newestFrameTimes(recentActivity), [collapsed, recentActivity],
  );
  const liveActivity = React.useMemo(() => {
    if (collapsed) return EMPTY_ACTIVITY;
    const byMember = new Map<string, number>();
    for (const agent of agents) {
      const at = agentLastActivity(agent, frameTimes);
      if (at !== undefined) byMember.set(agent.member_id, at);
    }
    return byMember;
  }, [agents, collapsed, frameTimes]);
  // Sorting by last activity holds still while a drag is in progress.
  const heldActivityRef = React.useRef(liveActivity);
  if (!draggingOrder) heldActivityRef.current = liveActivity;
  const sortActivity = view.sortBy !== "activity"
    ? EMPTY_ACTIVITY
    : draggingOrder ? heldActivityRef.current : liveActivity;
  const sortContext = React.useMemo<SidebarSortContext>(() => ({
    sortBy: view.sortBy,
    rank: new Map(agentOrder.map((key, index) => [key, index] as const)),
    lastActivity: (agent) => sortActivity.get(agent.member_id),
  }), [agentOrder, sortActivity, view.sortBy]);
  const flat = view.groupBy === "none";
  const filteredByAgent = activityFilter !== "all" || typeFilter !== "all";
  const searchActive = Boolean(q.trim()) || filteredByAgent;
  // Stay able to lift a filter even if its last worker leaves while the
  // menu is open. An ordinary team with no helpers needs no extra row.
  const agentTypes = React.useMemo(() => {
    const present = new Set<AgentTypeFilter>(agents.map(agentMembership));
    present.add(typeFilter);
    if (typeFilter === "all" && !present.has("helpers") && !present.has("retired")) return [];
    return (Object.keys(AGENT_TYPE_NAMES) as AgentTypeFilter[]).filter(id => id === "all" || present.has(id));
  }, [agents, typeFilter]);

  // The agents of the chosen mobs; all of them without a choice. A row is
  // in the mob the roster lists it under, so no row is lost to a choice.
  const listedMobIds = React.useMemo(() => new Set(mobTree.map((mob) => mob.mobId)), [mobTree]);
  const mobShown = React.useMemo(
    () => (chosenMobIds
      ? agents.filter((agent) => chosenMobIds.has(listedMobOf(agent, listedMobIds, primaryMobId) ?? ""))
      : agents),
    [agents, chosenMobIds, listedMobIds, primaryMobId],
  );
  // The Show filter reads the ledger's open runs; with All it never does,
  // so the roster does not re-filter on every ledger change.
  const filterLedger = activityFilter === "all" ? null : ledger;
  const matchesFilters = React.useCallback((agent: ConsoleAgent) =>
    (typeFilter === "all" || agentMembership(agent) === typeFilter)
    && (activityFilter === "all" || sidebarActivity(agent, agentOpenRun(filterLedger, agent)) === activityFilter),
  [typeFilter, activityFilter, filterLedger]);
  const shown = React.useMemo(
    () => filteredByAgent ? mobShown.filter(matchesFilters) : mobShown,
    [filteredByAgent, mobShown, matchesFilters],
  );
  const allRows = React.useMemo(() => classifySidebarAgents(agents, grouping), [agents, grouping]);
  const searchWords = React.useMemo(() => q.toLowerCase().split(/\s+/).filter(Boolean), [q]);
  const hasQuery = searchWords.length > 0;
  const searchIndex = React.useMemo(() => hasQuery ? sidebarSearchIndex(allRows) : null, [hasQuery, allRows]);
  const matchesSearch = React.useCallback((agent: ConsoleAgent) => {
    const text = searchIndex?.get(agent.member_id) ?? "";
    return searchWords.every(word => text.includes(word));
  }, [searchWords, searchIndex]);
  const filtered = React.useMemo(() => hasQuery ? shown.filter(matchesSearch) : shown, [shown, hasQuery, matchesSearch]);
  // If a search finds an agent outside the chosen activity or type, let
  // the person reveal the matches without losing their query or mob.
  const hiddenMatches = React.useMemo(() => {
    if (filtered.length || !filteredByAgent || !hasQuery) return 0;
    return mobShown.filter(matchesSearch).length;
  }, [filtered.length, filteredByAgent, mobShown, hasQuery, matchesSearch]);
  // With a mob chosen and nothing matching in it: how many agents of the
  // other mobs match, so the empty roster can say where the matches are.
  const matchesInOtherMobs = React.useMemo(() => {
    if (!chosenMobIds || filtered.length > 0 || !searchActive) return 0;
    return agents.filter((agent) =>
      !chosenMobIds.has(listedMobOf(agent, listedMobIds, primaryMobId) ?? "")
      && matchesFilters(agent)
      && matchesSearch(agent)).length;
  }, [agents, chosenMobIds, matchesFilters, filtered.length, listedMobIds, primaryMobId, matchesSearch, searchActive]);
  const partialCount = searchActive || chosenMobIds !== null;
  const mastNumbers = partialCount
    ? `${filtered.length.toLocaleString()} of ${agents.length.toLocaleString()}`
    : agents.length.toLocaleString();
  const mastUnit = agents.length === 1 ? " agent" : " agents";

  const sectionOrderStorageKey = React.useMemo(
    () => sidebarStorageKey(SIDEBAR_SECTION_ORDER_STORAGE_PREFIX, storageNamespace),
    [storageNamespace],
  );
  const subgroupOrderStorageKey = React.useMemo(
    () => sidebarStorageKey(SIDEBAR_SUBGROUP_ORDER_STORAGE_PREFIX, storageNamespace),
    [storageNamespace],
  );
  const [sectionOrder, setSectionOrder] = React.useState<string[]>(() => {
    return readSidebarStringList(localSidebarStorage(), sectionOrderStorageKey) || [];
  });
  React.useEffect(() => {
    setSectionOrder(reuseSidebarKeys(readSidebarStringList(localSidebarStorage(), sectionOrderStorageKey) || []));
  }, [sectionOrderStorageKey]);
  const [subgroupOrder, setSubgroupOrder] = React.useState<string[]>(() => {
    return readSidebarStringList(localSidebarStorage(), subgroupOrderStorageKey) || [];
  });
  React.useEffect(() => {
    setSubgroupOrder(reuseSidebarKeys(readSidebarStringList(localSidebarStorage(), subgroupOrderStorageKey) || []));
  }, [subgroupOrderStorageKey]);
  const classified = React.useMemo(
    () => filtered.length === agents.length ? allRows : visibleSidebarAgents(allRows, filtered),
    [filtered, agents.length, allRows],
  );
  // The category view's rows. The flat list and the mob view need them only
  // for Manual, where they give their default order and the one list every
  // view stores.
  const categoryGrouped = React.useMemo(
    () => ((flat || byMob) && view.sortBy !== "manual" ? null : orderSidebarGroups(classified, sortContext)),
    [byMob, classified, flat, sortContext, view.sortBy],
  );
  // Category view needs the complete order only when committing a move.
  const readCategorySequence = React.useCallback(
    () => (categoryGrouped && view.sortBy === "manual"
      ? sidebarCategorySequence(categoryGrouped, grouping, sectionOrder, subgroupOrder)
      : []),
    [categoryGrouped, grouping, sectionOrder, subgroupOrder, view.sortBy],
  );
  const categorySequence = React.useMemo(
    () => byMob || flat ? readCategorySequence() : null,
    [byMob, flat, readCategorySequence],
  );
  const grouped = React.useMemo(() => {
    if (byMob) {
      const defaultRank = new Map(categorySequence?.map((row, index) => [row.agent.member_id, index] as const));
      return groupSidebarAgentsByMob(classified, chosenMobTree, primaryMobId, sortContext, defaultRank);
    }
    return !flat && categoryGrouped ? categoryGrouped : orderFlatSidebarGroup(classified, categorySequence ?? [], sortContext);
  }, [byMob, categoryGrouped, categorySequence, chosenMobTree, classified, flat, primaryMobId, sortContext]);
  const sectionNames = React.useMemo(
    () => byMob
      ? chosenMobTree.map((mob) => sidebarMobBucket(mob.mobId))
      : flat
        ? (grouped.has(FLAT_SECTION_NAME) ? [FLAT_SECTION_NAME] : [])
        : orderedSectionNames(grouped, grouping),
    [byMob, chosenMobTree, flat, grouped, grouping],
  );
  const defaultCollapsedKey = React.useMemo(
    () => JSON.stringify((grouping?.sections || []).map((section) => [section.name, section.collapsed === true])),
    [grouping?.sections],
  );
  const sectionCollapseStorageKey = React.useMemo(
    () => sidebarStorageKey(SECTION_COLLAPSE_STORAGE_PREFIX, storageNamespace),
    [storageNamespace],
  );
  const subgroupCollapseStorageKey = React.useMemo(
    () => sidebarStorageKey(SUBGROUP_COLLAPSE_STORAGE_PREFIX, storageNamespace),
    [storageNamespace],
  );
  const [collapsedSections, setCollapsedSections] = React.useState<Set<string>>(() => {
    return collapsedSectionsForStorage(grouping, sectionCollapseStorageKey);
  });
  React.useEffect(() => {
    setCollapsedSections(reuseSidebarKeys(collapsedSectionsForStorage(grouping, sectionCollapseStorageKey)));
  }, [defaultCollapsedKey, grouping, sectionCollapseStorageKey]);
  const [collapsedSubgroups, setCollapsedSubgroups] = React.useState<Set<string>>(() => {
    return collapsedSubgroupsForStorage(subgroupCollapseStorageKey);
  });
  React.useEffect(() => {
    setCollapsedSubgroups(reuseSidebarKeys(collapsedSubgroupsForStorage(subgroupCollapseStorageKey)));
  }, [subgroupCollapseStorageKey]);
  const customSidebarButtons = React.useMemo(
    () => (customButtons || []).filter((button) => button.id && button.label && (button.control || button.href || button.panel)),
    [customButtons],
  );
  const completeSectionDrop = React.useCallback((
    target: string,
    where: SidebarDropPosition,
    draggedId = draggingOrderRef.current?.id,
    inputSource: "keyboard" | "pointer" = "pointer",
  ) => {
    if (!draggedId || draggedId === target) return;
    if (inputSource === "keyboard") {
      pendingOrderFocusRef.current = { kind: "section", id: draggedId };
    }
    setSectionOrder((current) => {
      const baseOrder = applySidebarOrder(sectionNames, current);
      const next = reorderSidebarOrderWithNavigationModel(baseOrder, draggedId, target, where, inputSource);
      writeSidebarStringList(localSidebarStorage(), sectionOrderStorageKey, next);
      return next;
    });
    setOrderAnnouncement(`Moved section ${draggedId} ${where} ${target}.`);
  }, [sectionNames, sectionOrderStorageKey]);
  const subgroupIdsForBucket = React.useCallback((bucket: string): string[] => {
    const list = grouped.get(bucket) || [];
    const ids = list
      .map((row) => row.subgroup)
      .filter((value): value is string => Boolean(value))
      .map((subgroup) => sidebarSubgroupStorageId(bucket, subgroup));
    return Array.from(new Set(ids));
  }, [grouped]);
  const completeSubgroupDrop = React.useCallback((
    target: string,
    bucket: string,
    where: SidebarDropPosition,
    draggedId = draggingOrderRef.current?.id,
    draggedBucket = draggingOrderRef.current?.bucket,
    inputSource: "keyboard" | "pointer" = "pointer",
  ) => {
    if (
      !draggedId ||
      draggedBucket !== bucket ||
      draggedId === target
    ) return;
    if (inputSource === "keyboard") {
      pendingOrderFocusRef.current = { kind: "subgroup", id: draggedId, bucket };
    }
    setSubgroupOrder((current) => {
      const bucketOrder = applySidebarOrder(subgroupIdsForBucket(bucket), current);
      const nextBucketOrder = reorderSidebarOrderWithNavigationModel(bucketOrder, draggedId, target, where, inputSource);
      const nextBucketSet = new Set(nextBucketOrder);
      const next = [
        ...current.filter((id) => !nextBucketSet.has(id)),
        ...nextBucketOrder,
      ];
      writeSidebarStringList(localSidebarStorage(), subgroupOrderStorageKey, next);
      return next;
    });
    setOrderAnnouncement(`Moved subgroup ${sidebarSubgroupStorageLabel(draggedId)} ${where} ${sidebarSubgroupStorageLabel(target)}.`);
  }, [subgroupIdsForBucket, subgroupOrderStorageKey]);
  // Why agents cannot be reordered right now, or null when they can.
  const agentReorderBlocked = view.sortBy !== "manual"
    ? "Choose Manual under Sort by in the roster view options to reorder agents."
    : searchActive
      ? typeFilter !== "all" ? "Clear the search and agent filters to reorder agents." : "Clear the search and the activity filter to reorder agents."
      // One order serves every mob: a move made while one mob shows would
      // move agents the person cannot see.
      : chosenMobIds
        ? "Show all mobs to reorder agents."
        : null;
  const completeAgentDrop = React.useCallback((
    target: string,
    where: SidebarDropPosition,
    draggedId: string,
    container: string,
    inputSource: "keyboard" | "pointer",
  ) => {
    if (!draggedId || draggedId === target) return;
    const siblings = virtualRowsRef.current.filter(
      (row): row is Extract<SidebarVirtualRow, { kind: "agent" }> => row.kind === "agent" && row.container === container,
    );
    const next = sidebarAgentOrderAfterMove({
      stored: agentOrder,
      agents,
      present: (categorySequence ?? readCategorySequence()).map((row) => sidebarAgentOrderKey(row.agent)),
      siblings: siblings.map((row) => sidebarAgentOrderKey(row.row.agent)),
      dragged: draggedId,
      target,
      where,
      inputSource,
    });
    if (!next) return;
    writeSidebarStringList(localSidebarStorage(), agentOrderStorageKey, next);
    setAgentOrder(next);
    if (inputSource === "keyboard") {
      pendingOrderFocusRef.current = { kind: "agent", id: draggedId, container };
    }
    const labelOf = (key: string) => {
      const found = siblings.find((row) => sidebarAgentOrderKey(row.row.agent) === key);
      return found ? sidebarAgentTitle(found.row.agent) : key;
    };
    setOrderAnnouncement(`Moved ${labelOf(draggedId)} ${where === "before" ? "above" : "below"} ${labelOf(target)}.`);
  }, [agentOrder, agentOrderStorageKey, agents, categorySequence, readCategorySequence]);
  const handleSectionOrderKeyDown = React.useCallback((event: React.KeyboardEvent<HTMLElement>, bucket: string) => {
    if (!event.altKey || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
    const ordered = applySidebarOrder(sectionNames, sectionOrder);
    const index = ordered.indexOf(bucket);
    const target = event.key === "ArrowUp" ? ordered[index - 1] : ordered[index + 1];
    if (!target) return;
    event.preventDefault();
    completeSectionDrop(target, event.key === "ArrowUp" ? "before" : "after", bucket, "keyboard");
  }, [completeSectionDrop, sectionNames, sectionOrder]);
  const handleSubgroupOrderKeyDown = React.useCallback((event: React.KeyboardEvent<HTMLElement>, storageKey: string, bucket: string) => {
    if (!event.altKey || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
    const ordered = applySidebarOrder(subgroupIdsForBucket(bucket), subgroupOrder);
    const index = ordered.indexOf(storageKey);
    const target = event.key === "ArrowUp" ? ordered[index - 1] : ordered[index + 1];
    if (!target) return;
    event.preventDefault();
    completeSubgroupDrop(target, bucket, event.key === "ArrowUp" ? "before" : "after", storageKey, bucket, "keyboard");
  }, [completeSubgroupDrop, subgroupIdsForBucket, subgroupOrder]);
  const handleAgentOrderKeyDown = React.useCallback((
    event: React.KeyboardEvent<HTMLElement>,
    row: Extract<SidebarVirtualRow, { kind: "agent" }>,
  ): boolean => {
    if (!event.altKey || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return false;
    event.preventDefault();
    if (agentReorderBlocked) {
      setOrderAnnouncement(agentReorderBlocked);
      return true;
    }
    const key = sidebarAgentOrderKey(row.row.agent);
    const siblings = virtualRowsRef.current
      .filter((candidate): candidate is Extract<SidebarVirtualRow, { kind: "agent" }> =>
        candidate.kind === "agent" && candidate.container === row.container)
      .map((candidate) => sidebarAgentOrderKey(candidate.row.agent));
    const index = siblings.indexOf(key);
    const up = event.key === "ArrowUp";
    const target = index < 0 ? undefined : up ? siblings[index - 1] : siblings[index + 1];
    if (!target) {
      setOrderAnnouncement(`${sidebarAgentTitle(row.row.agent)} is already ${up ? "first" : "last"}.`);
      return true;
    }
    completeAgentDrop(target, up ? "before" : "after", key, row.container, "keyboard");
    return true;
  }, [agentReorderBlocked, completeAgentDrop]);
  const beginPointerOrderDrag = React.useCallback((
    event: React.PointerEvent<HTMLElement>,
    item: SidebarOrderItem,
  ) => {
    if (event.button !== 0) return;
    event.preventDefault();
    pointerDragRef.current = {
      ...item,
      startX: event.clientX,
      startY: event.clientY,
      lastX: event.clientX,
      lastY: event.clientY,
      previewWidth: event.currentTarget.closest(".sidebar")?.getBoundingClientRect().width || event.currentTarget.getBoundingClientRect().width,
      moved: false,
      over: null,
    };
    setDraggingOrder(item);
    draggingOrderRef.current = item;
  }, []);
  // The drop target under the pointer: a row of the dragged kind (for an
  // agent, of its container), above or below its middle.
  const updatePointerOrderTarget = React.useCallback((clientX: number, clientY: number) => {
    const drag = pointerDragRef.current;
    if (!drag) return;
    const hit = document.elementFromPoint(clientX, clientY);
    // An agent's pin and copy actions sit beside its row's button, so a
    // pointer on them is over that row too.
    const target = hit?.closest<HTMLElement>("[data-sidebar-order-kind]")
      ?? hit?.closest(".agent-row")?.querySelector<HTMLElement>("[data-sidebar-order-kind]");
    const kind = target?.dataset.sidebarOrderKind as SidebarOrderKind | undefined;
    const id = target?.dataset.sidebarOrderId;
    const bucket = target?.dataset.sidebarOrderBucket;
    const container = target?.dataset.sidebarOrderContainer;
    if (
      !target || !kind || !id || kind !== drag.kind || id === drag.id
      || (kind === "subgroup" && bucket !== drag.bucket)
      || (kind === "agent" && container !== drag.container)
    ) {
      drag.over = null;
      setDragOverOrder(null);
      return;
    }
    const rect = target.getBoundingClientRect();
    const where: SidebarDropPosition = clientY > rect.top + rect.height / 2 ? "after" : "before";
    drag.over = { id, bucket, where };
    let indicatorId = id;
    if (kind === "agent") {
      // "After" an agent means after its whole subtree, so its last
      // visible descendant draws the line.
      const rows = virtualRowsRef.current;
      const index = agentOrderRowIndex(rows, { kind, id, container });
      const indicatorRow = index < 0 ? undefined : rows[where === "after" ? agentSubtreeEnd(rows, index) : index];
      indicatorId = indicatorRow?.key || id;
    }
    setDragOverOrder({ kind, id, where, indicatorId });
  }, []);
  const movePointerOrderDrag = React.useCallback((event: Pick<PointerEvent | React.PointerEvent<HTMLElement>, "clientX" | "clientY" | "preventDefault">) => {
    const drag = pointerDragRef.current;
    if (!drag) return;
    drag.lastX = event.clientX;
    drag.lastY = event.clientY;
    if (!drag.moved && Math.max(Math.abs(event.clientX - drag.startX), Math.abs(event.clientY - drag.startY)) < 4) return;
    drag.moved = true;
    event.preventDefault();
    setDragPreview({
      x: event.clientX,
      y: event.clientY,
      width: drag.previewWidth,
    });
    updatePointerOrderTarget(event.clientX, event.clientY);
  }, [updatePointerOrderTarget]);
  // A pointerup drops the dragged row where it is over; a pointercancel
  // (the browser took the pointer away) ends the drag without moving it.
  const finishPointerOrderDrag = React.useCallback((drop: boolean) => {
    const drag = pointerDragRef.current;
    if (!drag) return;
    pointerDragRef.current = null;
    if (drop && drag.moved && drag.over) {
      if (drag.kind === "section") {
        completeSectionDrop(drag.over.id, drag.over.where, drag.id, "pointer");
      } else if (drag.kind === "subgroup") {
        if (drag.over.bucket) {
          completeSubgroupDrop(drag.over.id, drag.over.bucket, drag.over.where, drag.id, drag.bucket, "pointer");
        }
      } else if (drag.container) {
        completeAgentDrop(drag.over.id, drag.over.where, drag.id, drag.container, "pointer");
      }
      suppressOrderClickRef.current = true;
      window.setTimeout(() => {
        suppressOrderClickRef.current = false;
      }, 0);
    }
    draggingOrderRef.current = null;
    setDraggingOrder(null);
    setDragOverOrder(null);
    setDragPreview(null);
  }, [completeAgentDrop, completeSectionDrop, completeSubgroupDrop]);
  React.useEffect(() => {
    if (!draggingOrder) return undefined;
    const onMove = (event: PointerEvent) => movePointerOrderDrag(event);
    const onDrop = () => finishPointerOrderDrag(true);
    const onCancel = () => finishPointerOrderDrag(false);
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onDrop);
    window.addEventListener("pointercancel", onCancel);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onDrop);
      window.removeEventListener("pointercancel", onCancel);
    };
  }, [draggingOrder, finishPointerOrderDrag, movePointerOrderDrag]);
  const virtualRows = React.useMemo<SidebarVirtualRow[]>(() => {
    if (byMob) {
      return visibleNavigationRows(buildMobSidebarVirtualRows({
        tree: chosenMobTree,
        grouped,
        collapsedSections,
        pinnedAgentIds,
        searchActive,
        order: sortContext,
      }));
    }
    return visibleNavigationRows(buildSidebarVirtualRows({
      sectionNames,
      grouped,
      grouping,
      collapsedSections,
      collapsedSubgroups,
      pinnedAgentIds,
      sectionOrder,
      subgroupOrder,
      searchActive,
      flat,
      order: sortContext,
    }));
  }, [byMob, chosenMobTree, sectionNames, grouped, grouping, collapsedSections, collapsedSubgroups, pinnedAgentIds, sectionOrder, subgroupOrder, searchActive, flat, sortContext]);
  virtualRowsRef.current = virtualRows;
  const branches = React.useMemo(() => sidebarBranches(virtualRows), [virtualRows]);
  const agentSiblingCounts = React.useMemo(() => {
    const counts = new Map<string, number>();
    for (const row of virtualRows) {
      if (row.kind === "agent") counts.set(row.container, (counts.get(row.container) || 0) + 1);
    }
    return counts;
  }, [virtualRows]);
  // An agent listed under a mob steps in with its mob's header.
  const mobIndentByBucket = React.useMemo(() => {
    const indents = new Map<string, number>();
    for (const row of virtualRows) {
      if (row.kind === "section" && row.mob) indents.set(row.bucket, mobIndentPx(row.mob.depth));
    }
    return indents;
  }, [virtualRows]);
  const virtualOffsets = React.useMemo(() => sidebarVirtualOffsets(virtualRows, density), [virtualRows, density]);
  const [listRef, listHeight, shortActions] = useRosterSize<HTMLDivElement>(collapsed);
  const [scrollTop, setWindowTop] = React.useState(0);
  const exactTop = React.useRef(0);
  const requestedTop = React.useRef(0);
  // Native scrolling can use a third of the overscan before we need
  // another window. Keyboard jumps, pinning and dragging move it at once.
  const setScrollTop = React.useCallback((top: number, nativeScroll = false) => {
    exactTop.current = top;
    if (nativeScroll && Math.abs(top - requestedTop.current) < SIDEBAR_OVERSCAN_PX / 3) return;
    requestedTop.current = top;
    setWindowTop(top);
  }, []);
  // Collapsing unmounts the list but keeps the virtual window. Restore
  // its DOM offset before paint so the visible rows line up on reopening.
  const wasCollapsed = React.useRef(collapsed);
  React.useLayoutEffect(() => {
    if (collapsed) setViewMenuOpen(false);
    else if (wasCollapsed.current && listRef.current) {
      listRef.current.scrollTop = exactTop.current;
      setScrollTop(listRef.current.scrollTop);
    }
    wasCollapsed.current = collapsed;
  }, [collapsed, listRef, setScrollTop]);
  // A search, a filter, a grouping or a sort the person picks, or another
  // mob choice, starts the list at its top. The default grouping settling
  // with the first mob list does not: it is no choice of the person's.
  const pickedGroupBy = storedView?.groupBy ?? null;
  React.useEffect(() => {
    setScrollTop(0);
    if (listRef.current) listRef.current.scrollTop = 0;
  }, [q, activityFilter, typeFilter, grouping, pickedGroupBy, view.sortBy, selectedMobId, listRef, setScrollTop]);
  // A drag near the list's top or bottom edge scrolls the list, so a row
  // can move past what is on screen.
  React.useEffect(() => {
    if (!draggingOrder || typeof window === "undefined" || typeof window.requestAnimationFrame !== "function") return undefined;
    let frame = 0;
    const step = () => {
      const drag = pointerDragRef.current;
      const list = listRef.current;
      if (drag?.moved && list) {
        const rect = list.getBoundingClientRect();
        const fromTop = drag.lastY - rect.top;
        const fromBottom = rect.bottom - drag.lastY;
        const inside = drag.lastX >= rect.left && drag.lastX <= rect.right;
        let delta = 0;
        if (inside && fromTop < SIDEBAR_DRAG_EDGE_PX) {
          delta = -Math.ceil(((SIDEBAR_DRAG_EDGE_PX - Math.max(0, fromTop)) / SIDEBAR_DRAG_EDGE_PX) * SIDEBAR_DRAG_EDGE_MAX_STEP_PX);
        } else if (inside && fromBottom < SIDEBAR_DRAG_EDGE_PX) {
          delta = Math.ceil(((SIDEBAR_DRAG_EDGE_PX - Math.max(0, fromBottom)) / SIDEBAR_DRAG_EDGE_PX) * SIDEBAR_DRAG_EDGE_MAX_STEP_PX);
        }
        if (delta !== 0) {
          const before = list.scrollTop;
          list.scrollTop = Math.max(0, Math.min(list.scrollHeight - list.clientHeight, before + delta));
          if (list.scrollTop !== before) {
            setScrollTop(list.scrollTop);
            updatePointerOrderTarget(drag.lastX, drag.lastY);
          }
        }
      }
      frame = window.requestAnimationFrame(step);
    };
    frame = window.requestAnimationFrame(step);
    return () => window.cancelAnimationFrame(frame);
  }, [draggingOrder, listRef, updatePointerOrderTarget, setScrollTop]);
  const visibleRange = React.useMemo(() => sidebarVisibleRange({
    rowCount: virtualRows.length,
    offsets: virtualOffsets.offsets,
    total: virtualOffsets.total,
    scrollTop,
    listHeight,
  }), [listHeight, scrollTop, virtualOffsets, virtualRows.length]);
  const visibleRows = React.useMemo(
    () => virtualRows.slice(visibleRange.start, visibleRange.end),
    [virtualRows, visibleRange],
  );
  React.useLayoutEffect(() => {
    const pending = pendingOrderFocusRef.current;
    const list = listRef.current;
    if (!pending || !list) return;
    let rowIndex = virtualRows.findIndex((row) => pendingOrderFocusMatchesRow(pending, row));
    // A pin can carry the whole family across the virtual window. If
    // its destination is folded, keep a nearby keyboard target instead.
    if (rowIndex < 0 && pending.kind === "pin") {
      const pinned = virtualRows.findIndex(row => row.kind === "section" && row.pinned && row.collapsed);
      rowIndex = pinned >= 0 ? pinned : Math.min(pending.index, virtualRows.length - 1);
    }
    if (rowIndex < 0) {
      pendingOrderFocusRef.current = null;
      return;
    }
    const rowTop = virtualOffsets.offsets[rowIndex] || 0;
    const rowBottom = rowTop + virtualRowHeight(virtualRows[rowIndex]!, density);
    const currentTop = list.scrollTop;
    if (listHeight > 0) {
      const currentBottom = currentTop + listHeight;
      const nextTop = rowTop < currentTop
        ? rowTop
        : rowBottom > currentBottom
          ? Math.max(0, rowBottom - listHeight)
          : currentTop;
      if (nextTop !== currentTop) {
        list.scrollTop = nextTop;
        setScrollTop(nextTop);
        // A small native scroll may still be using the destination
        // window. In that case no new commit will restore focus for us.
        if (nextTop !== scrollTop) return;
      }
    }
    const restoreFocus = () => {
      if (pendingOrderFocusRef.current !== pending || !list.isConnected) return;
      const target = pending.kind === "pin"
        ? list.querySelector<HTMLElement>(`[data-roster-index="${rowIndex}"] :is(.agent__pin, .agent__more)`)
          ?? list.querySelector<HTMLElement>(`[data-roster-index="${rowIndex}"] :is(button[aria-expanded], .agent)`)
        : Array.from(list.querySelectorAll<HTMLElement>("[data-sidebar-order-kind]"))
            .find((element) => pendingOrderFocusMatchesElement(pending, element));
      target?.focus({ preventScroll: true });
      pendingOrderFocusRef.current = null;
    };
    if (typeof window.requestAnimationFrame === "function") {
      const frame = window.requestAnimationFrame(restoreFocus);
      return () => window.cancelAnimationFrame(frame);
    }
    const timer = window.setTimeout(restoreFocus, 0);
    return () => window.clearTimeout(timer);
  }, [density, listHeight, listRef, scrollTop, setScrollTop, virtualOffsets, virtualRows]);
  const dragPreviewRows = React.useMemo(
    () => sidebarDragPreviewRows(virtualRows, draggingOrder),
    [virtualRows, draggingOrder],
  );
  // A click that ends a drag does not open the agent it ended on. Opening an
  // agent closes the roster view menu: the user has moved on.
  const selectUnlessDropped = React.useCallback((agent: ConsoleAgent) => {
    if (suppressOrderClickRef.current) return;
    setViewMenuOpen(false);
    onSelect(agent);
  }, [onSelect]);

  // Arrow through the displayed roster in its actual order, including group
  // toggles. Home/End and a search can jump beyond the mounted window.
  // Keep the target's identity across a live sort, even if the window
  // unmounts it. A scroll alone must never pull the user back to a row.
  const pendingRow = React.useRef<{ key: string; origin: Element | null } | null>(null);
  const focusedAgent = React.useRef<{ key: string; element: HTMLElement; index: number } | null>(null);
  const focusRow = React.useCallback((index: number) => {
    const list = listRef.current;
    const target = list?.querySelector<HTMLElement>(
      `[data-roster-index="${index}"] :is(button[aria-expanded], .agent)`,
    );
    target?.focus();
    return !!target;
  }, [listRef]);
  React.useLayoutEffect(() => {
    const list = listRef.current;
    const focused = focusedAgent.current;
    let pending = pendingRow.current;
    pendingRow.current = null;
    if (focused?.element.isConnected) {
      focused.index = Number(focused.element.closest<HTMLElement>("[data-roster-index]")?.dataset.rosterIndex);
    } else if (focused) {
      focusedAgent.current = null;
      if (!pending && virtualRows[focused.index]?.key !== focused.key) {
        pending = { key: focused.key, origin: focused.element };
      }
    }
    if (!list || !pending || pendingOrderFocusRef.current) return;
    const active = list.ownerDocument.activeElement;
    if (active !== pending.origin && active !== list.ownerDocument.body) return;
    const index = virtualRows.findIndex(row => row.key === pending.key);
    if (index < 0 || focusRow(index)) return;
    list.scrollTop = virtualOffsets.offsets[index] ?? 0;
    if (list.scrollTop === scrollTop) return;
    pendingRow.current = pending;
    setScrollTop(list.scrollTop);
  }, [visibleRows, focusRow, listRef, virtualRows, virtualOffsets, scrollTop, setScrollTop]);

  function handleRosterKeys(event: React.KeyboardEvent<HTMLElement>) {
    if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey
      || event.nativeEvent.isComposing || event.keyCode === 229) return;
    const fromSearch = event.target === searchRef.current;
    const { key } = event;
    if (fromSearch && key === "Escape" && q) {
      event.preventDefault();
      setQ("");
      return;
    }
    const list = listRef.current;
    if (!list) return;
    if (fromSearch && key === "Enter" && q.trim() && filtered.length === 1 && !event.repeat) {
      event.preventDefault();
      selectUnlessDropped(filtered[0]!);
      return;
    }
    const edge = key === "Home" || key === "End";
    if (key !== "ArrowUp" && key !== "ArrowDown" && (!edge || fromSearch)) return;
    const direction = key === "ArrowDown" || key === "Home" ? 1 : -1;
    const current = (event.target as HTMLElement).closest<HTMLElement>("[data-roster-index]");
    if (!fromSearch && !current) return;
    let index = edge || fromSearch
      ? direction > 0 ? 0 : virtualRows.length - 1
      : Number(current?.dataset.rosterIndex) + direction;
    while (index >= 0 && index < virtualRows.length) {
      const row = virtualRows[index]!;
      if (row.kind !== "empty" && (!fromSearch || row.kind === "agent")) break;
      index += direction;
    }
    if (index < 0 || index >= virtualRows.length) {
      if (!fromSearch && direction < 0) {
        event.preventDefault();
        searchRef.current?.focus();
      }
      return;
    }
    event.preventDefault();
    if (focusRow(index)) return;
    pendingRow.current = { key: virtualRows[index]!.key, origin: list.ownerDocument.activeElement };
    list.scrollTop = virtualOffsets.offsets[index] ?? 0;
    setScrollTop(list.scrollTop);
  }

  // "/" focuses the roster search, unless the focus is in a text field or a
  // panel took the key for its own search (it prevents the default).
  React.useEffect(() => {
    if (collapsed || inactive || typeof window === "undefined") return undefined;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "/" || event.ctrlKey || event.metaKey || event.altKey || event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      const target = event.target as HTMLElement | null;
      if (target?.isContentEditable || target?.closest?.("input, textarea, select, [contenteditable], [role=textbox], [role=combobox], [role=dialog], [role=menu], [aria-modal=true], .cc-drawer, .cc-drawer-layout__drawer")) return;
      const input = searchRef.current;
      if (!input) return;
      event.preventDefault();
      input.focus();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [collapsed, inactive]);

  // The Workbench list folds away; the choice is the user's, kept per user.
  const workbenchStorageKey = React.useMemo(
    () => sidebarStorageKey(SIDEBAR_WORKBENCH_STORAGE_PREFIX, preferenceNamespace),
    [preferenceNamespace],
  );
  const [workbenchCollapsed, setWorkbenchCollapsed] = React.useState(
    () => readSidebarFlag(localSidebarStorage(), workbenchStorageKey),
  );
  React.useEffect(() => {
    setWorkbenchCollapsed(readSidebarFlag(localSidebarStorage(), workbenchStorageKey));
  }, [workbenchStorageKey]);
  const workbenchList = React.useRef<HTMLDivElement>(null);
  const workbenchToggle = React.useRef<HTMLButtonElement>(null);
  // A pane switch or a shortcut can activate a view below the fold. Move
  // only this list, leaving keyboard focus and the roster scroll alone.
  React.useLayoutEffect(() => {
    const list = workbenchList.current;
    const active = list?.querySelector<HTMLElement>('[aria-current="true"]');
    if (!list || !active) return;
    const reveal = () => {
      if (list.scrollHeight <= list.clientHeight) return;
      const item = list.contains(document.activeElement) ? document.activeElement! : active;
      const bounds = list.getBoundingClientRect();
      const row = item.getBoundingClientRect();
      if (row.top < bounds.top) list.scrollTop += row.top - bounds.top;
      else if (row.bottom > bounds.bottom) list.scrollTop += row.bottom - bounds.bottom;
    };
    reveal();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(reveal);
    observer.observe(list);
    return () => observer.disconnect();
  }, [activeControl, activeCustomPanelId, activeOperatorPanelId, collapsed, workbenchCollapsed, navKinds, customPanels.length, customSidebarButtons.length]);
  const toggleWorkbench = React.useCallback(() => {
    setWorkbenchCollapsed((current) => {
      const next = !current;
      writeSidebarFlag(localSidebarStorage(), workbenchStorageKey, next);
      return next;
    });
  }, [workbenchStorageKey]);

  // Logs: errors since the last visit. A Logs view shown in the workspace is
  // a visit for as long as it shows; the time is kept per user.
  const logsShown = Boolean(openControls?.includes("logs"));
  const logsSeenStorageKey = React.useMemo(
    () => sidebarStorageKey(SIDEBAR_LOGS_SEEN_STORAGE_PREFIX, preferenceNamespace),
    [preferenceNamespace],
  );
  const [logsSeenAtMs, setLogsSeenAtMs] = React.useState(
    () => readSidebarTime(localSidebarStorage(), logsSeenStorageKey),
  );
  React.useEffect(() => {
    setLogsSeenAtMs(readSidebarTime(localSidebarStorage(), logsSeenStorageKey));
  }, [logsSeenStorageKey]);
  React.useEffect(() => {
    if (!logsShown || typeof window === "undefined") return undefined;
    const visit = () => {
      const now = Date.now();
      setLogsSeenAtMs(now);
      writeSidebarTime(localSidebarStorage(), logsSeenStorageKey, now);
    };
    visit();
    const timer = window.setInterval(visit, 5_000);
    return () => {
      window.clearInterval(timer);
      visit();
    };
  }, [logsShown, logsSeenStorageKey]);
  const logsErrors = React.useMemo(
    () => (collapsed || logsShown ? 0 : logsErrorCount(recentActivity, logsSeenAtMs)),
    [collapsed, logsSeenAtMs, logsShown, recentActivity],
  );

  // What needs attention behind each view (B14): approvals waiting, agents
  // that are not well, errors since the Logs were last seen, and what the
  // host counts (WorkGraph blocked, Memory waiting for review).
  const healthAttention = React.useMemo(() => healthNavAttention(agents), [agents]);
  const approvalViewer = useApprovalViewer();
  const pendingApprovals = pendingApprovalCount(approvals, approvalViewer);
  const attentionByKind = React.useMemo<Partial<Record<NavKind, SidebarNavAttention>>>(() => {
    const out: Partial<Record<NavKind, SidebarNavAttention>> = { ...navAttention };
    // The sets of a list that was read: the same count as the inbox's Pending tab.
    const questionSets = countedQuestionSets(questionSetStatus, questionSetCount);
    if (pendingApprovals > 0 || questionSets > 0 || alertCount > 0) {
      // The Approvals view lists all three: the requests that wait for a
      // decision, the alerts agents raised and the sets of questions agents
      // asked a person.
      out.gating = {
        count: pendingApprovals + questionSets + alertCount,
        tone: "warn",
        description: [
          pendingApprovals > 0 ? `${pendingApprovals} pending ${pendingApprovals === 1 ? "approval" : "approvals"}` : "",
          alertCount > 0 ? `${alertCount} ${alertCount === 1 ? "alert" : "alerts"}` : "",
          questionSets > 0 ? `${questionSets} question ${questionSets === 1 ? "set" : "sets"}` : "",
        ].filter(Boolean).join(", "),
      };
    }
    if (healthAttention) out.health = healthAttention;
    if (logsErrors > 0) {
      out.logs = {
        count: logsErrors,
        tone: "crit",
        description: `${logsErrors} ${logsErrors === 1 ? "error" : "errors"} since you last looked`,
      };
    }
    return out;
  }, [alertCount, healthAttention, logsErrors, navAttention, pendingApprovals, questionSetCount, questionSetStatus]);
  const workbenchAttention = React.useMemo(() => {
    let count = 0;
    let tone: SidebarNavAttention["tone"] = "warn";
    for (const kind of navKinds) {
      const attention = attentionByKind[kind];
      if (!attention) continue;
      count += attention.count;
      if (attention.tone === "crit") tone = "crit";
    }
    return count > 0 ? { count, tone } : null;
  }, [attentionByKind, navKinds]);
  const navDescriptionId = React.useId();

  // The roster view popover's controls (A5): Show, Group by, Sort by.
  const viewControls = React.useMemo<ReadonlyArray<ViewOptionsControl<string>>>(() => [
    {
      label: "Show",
      ariaLabel: "Agent activity",
      testId: "sidebar-view-activity",
      value: activityFilter,
      options: [
        { id: "all", label: "All", testId: "sidebar-view-activity:all" },
        { id: "working", label: "Working", title: "Working now", testId: "sidebar-view-activity:working" },
        { id: "quiet", label: "Quiet", title: "Not working now", testId: "sidebar-view-activity:quiet" },
        { id: "unknown", label: "Unknown", title: "No status reported", testId: "sidebar-view-activity:unknown" },
      ],
      onChange: (id: string) => {
        if (typeFilter === "retired" && id !== "all") setTypeFilter("all");
        setActivityFilter(id === "working" || id === "quiet" || id === "unknown" ? id : "all");
      },
    },
    ...(agentTypes.length ? [{
      label: "Agent type",
      testId: "sidebar-view-type",
      value: typeFilter,
      options: agentTypes.map(id => ({
        id, label: id === "all" ? "All" : AGENT_TYPE_NAMES[id], testId: `sidebar-view-type:${id}`,
      })),
      onChange: (id: string) => {
        if (id === "retired") setActivityFilter("all");
        setTypeFilter(id as AgentTypeFilter);
      },
    }] : []),
    {
      label: "Group by",
      testId: "sidebar-view-group",
      value: view.groupBy,
      options: [
        ...(multipleMobs || byMob ? [{ id: "mob", label: "Mob", title: "Each mob, with the mobs nested under it", testId: "sidebar-view-group:mob" }] : []),
        { id: "category", label: "Category", testId: "sidebar-view-group:category" },
        { id: "none", label: "None", testId: "sidebar-view-group:none" },
      ],
      onChange: (id: string) => {
        const groupBy = normalizeConsoleSidebarGroupBy(id);
        if (groupBy === "mob") setPickedMobGrouping(true);
        updateView({ groupBy });
      },
    },
    {
      label: "Sort by",
      testId: "sidebar-view-sort",
      value: view.sortBy,
      options: [
        { id: "manual", label: "Manual", testId: "sidebar-view-sort:manual" },
        { id: "name", label: "Name", testId: "sidebar-view-sort:name" },
        { id: "activity", label: "Last activity", testId: "sidebar-view-sort:activity" },
      ],
      onChange: (id: string) => updateView({ sortBy: normalizeConsoleSidebarSortBy(id) }),
      hint: view.sortBy === "manual" ? "Manual order: drag agents to reorder" : "Switch to Manual to drag agents",
    },
  ], [activityFilter, agentTypes, typeFilter, byMob, multipleMobs, updateView, view.groupBy, view.sortBy]);

  // Copy mob ID: through the console's clipboard helper, which works on a
  // plain-http origin too, with the outcome said beside the mob for a moment.
  const [mobCopy, setMobCopy] = React.useState<{ mobId: string; copied: boolean } | null>(null);
  const mobCopyTimerRef = React.useRef<number | null>(null);
  React.useEffect(() => () => {
    if (mobCopyTimerRef.current !== null) window.clearTimeout(mobCopyTimerRef.current);
  }, []);
  const copyMobId = React.useCallback((mobId: string) => {
    void copyTextToClipboard(mobId).then((copied) => {
      setMobCopy({ mobId, copied });
      if (mobCopyTimerRef.current !== null) window.clearTimeout(mobCopyTimerRef.current);
      mobCopyTimerRef.current = window.setTimeout(() => {
        setMobCopy(null);
        mobCopyTimerRef.current = null;
      }, 1600);
    });
  }, []);

  // A mob's header in the roster grouped by mob: its name for people (with
  // what tells it apart from another mob of that name, in muted text), its
  // count, a status mark and, for a mob that is not running, its state in
  // words; indented by its depth. The tooltip adds its creator, the mob it
  // is nested under and its id. Beside it, a discreet "..." (shown on hover
  // or focus) chooses the mob or all mobs and copies the id.
  const renderMobSection = (
    row: Extract<SidebarVirtualRow, { kind: "section" }>,
    header: SidebarMobHeader,
  ): React.JSX.Element => {
    const { node } = header;
    // A mob that is not loaded (asleep, or unavailable) has no rows and no
    // count. Opening an asleep one is the person's act: it is reported to
    // the host, which wakes it; until the rows arrive it reads "Waking".
    const asleep = node.state === "dormant";
    const waking = !node.loaded && wakingMobIds?.has(node.mobId) === true;
    const stateWords = waking ? "Waking" : mobStateWords(node.state);
    const countText = node.loaded ? agentCountText(row.count) : null;
    const openAsleep = asleep && onOpenMob ? () => onOpenMob(node.mobId) : undefined;
    const fullName = mobFullName(node);
    const parent = node.parentMobId ? mobTree.find((mob) => mob.mobId === node.parentMobId) : undefined;
    const tooltip = [
      fullName,
      stateWords,
      countText,
      node.hostName ? `Created by ${node.hostName}` : null,
      parent ? `In ${mobFullName(parent)}` : null,
      `Mob ID ${node.mobId}`,
    ].filter(Boolean).join(" · ");
    const collapseKey = row.collapseKey ?? row.bucket;
    const showAll: MenuEntry = {
      kind: "item",
      id: "all",
      label: "Show all mobs",
      onSelect: () => onSelectMob?.(null),
      testId: "sidebar-mob-all",
    };
    const items: MenuEntry[] = [
      ...(onSelectMob
        ? selectedMobId === node.mobId
          ? [showAll]
          : [
            {
              kind: "item" as const,
              id: "only",
              label: "Show only this mob",
              onSelect: () => {
                openAsleep?.();
                onSelectMob(node.mobId);
              },
              testId: `sidebar-mob-only:${node.mobId}`,
            },
            ...(selectedMobId ? [showAll] : []),
          ]
        : []),
      {
        kind: "item",
        id: "copy",
        label: "Copy mob ID",
        onSelect: () => copyMobId(node.mobId),
        testId: `sidebar-mob-copy:${node.mobId}`,
      },
    ];
    return (
      <div
        className="sidebar__section sidebar__mob cc-reveal-host"
        data-collapsed={row.collapsed || !node.loaded ? "true" : undefined}
        data-depth={header.depth}
        data-state={node.state}
        data-testid={`sidebar-mob:${node.mobId}`}
        style={{ "--sidebar-mob-indent": `${mobIndentPx(header.depth)}px` } as React.CSSProperties}
      >
        <button
          type="button"
          className="sidebar__sec-head sidebar__sec-head--button sidebar__mob-head"
          aria-expanded={node.loaded ? !row.collapsed : false}
          aria-label={[fullName, stateWords, countText].filter(Boolean).join(", ")}
          title={tooltip}
          data-testid={`sidebar-mob-toggle:${node.mobId}`}
          onClick={() => {
            openAsleep?.();
            setCollapsedSections((current) => {
              const next = new Set(current);
              // A mob that is not loaded has nothing to fold: opening it
              // leaves it unfolded for the rows that arrive.
              if (!node.loaded) next.delete(collapseKey);
              else if (next.has(collapseKey)) next.delete(collapseKey);
              else next.add(collapseKey);
              writeSidebarStringSet(localSidebarStorage(), sectionCollapseStorageKey, next);
              return next;
            });
          }}
        >
          {/* The mark, the name, what tells it apart and the count stay on
              the header's line: the name alone truncates. The state word
              follows when the line has room for it. */}
          <span className="sidebar__mob-title">
            <StatusMark tone={mobStateTone(node.state)} className="sidebar__mob-mark" />
            <span className="sidebar__sec-label sidebar__mob-label">{node.name}</span>
            {node.detail ? (
              <span className="sidebar__mob-detail" data-testid={`sidebar-mob-detail:${node.mobId}`}>{node.detail}</span>
            ) : null}
            {node.loaded ? (
              <span className="sidebar__sec-count" data-testid={`sidebar-mob-count:${node.mobId}`}>{row.count}</span>
            ) : null}
          </span>
          {node.state !== "running" ? (
            <span className="sidebar__mob-state" data-testid={`sidebar-mob-state:${node.mobId}`}>{stateWords}</span>
          ) : null}
          <span className="sidebar__sec-chevron cc-reveal" aria-hidden="true">
            <Icon name="i-chevron" />
          </span>
        </button>
        <OverflowMenu
          label={`More actions for ${fullName}`}
          items={items}
          size="sm"
          quiet
          reveal
          triggerTestId={`sidebar-mob-menu:${node.mobId}`}
          triggerClassName="sidebar__mob-menu"
          testId={`sidebar-mob-actions:${node.mobId}`}
        />
        {mobCopy?.mobId === node.mobId ? (
          <span
            className="sidebar__mob-copied"
            role="status"
            data-copied={mobCopy.copied ? "true" : "false"}
            data-testid={`sidebar-mob-copied:${node.mobId}`}
          >
            {mobCopy.copied ? "Mob ID copied" : "Could not copy"}
          </span>
        ) : null}
      </div>
    );
  };

  if (collapsed) {
    return (
      <aside
        className="sidebar sidebar--collapsed"
        data-collapsed="true"
        data-testid="sidebar-root"
      >
        <button type="button" className="shell__expand" aria-label="Show navigation" title="Expand sidebar" onClick={onExpand} disabled={inactive}>
          <i className="sidebar__grip" aria-hidden="true" />
        </button>
      </aside>
    );
  }

  // Count live marks in the mounted window only. Read each agent's
  // status once, including health problems that supersede a live mark.
  const statuses = visibleRows.map(row => row.kind === "agent"
    ? agentRowStatus(row.row.agent, agentOpenRun(ledger, row.row.agent)) : null);
  const liveMarks = statuses.reduce((count, status) => count + Number(status?.tone === "live"), 0);

  return (
    <aside className="sidebar" aria-label="Navigation and roster" tabIndex={-1} inert={inactive} data-testid="sidebar-root" data-density={density}>
      <div
        aria-live="polite"
        data-testid="sidebar-reorder-live"
        style={{
          position: "absolute",
          width: 1,
          height: 1,
          padding: 0,
          margin: -1,
          overflow: "hidden",
          clip: "rect(0 0 0 0)",
          whiteSpace: "nowrap",
          border: 0,
        }}
      >
        {orderAnnouncement}
      </div>
      {approvals || hostAttentionCount || attentionReplyCount || questionSetCount || alertCount || questionSetStatus === "stale" || questionSetStatus === "unavailable" ? <ApprovalAttention snapshot={approvals} hostItems={hostAttentionCount} replies={attentionReplyCount} questionSets={questionSetCount} questionStatus={questionSetStatus} alerts={alertCount} onOpen={onOpenApproval || (() => onOpenControl("gating"))} /> : null}
      {/* The Workbench comes before the roster's mast, so the mast's search
          and view controls sit directly above the roster list. */}
      {(navKinds.length > 0 || customSidebarButtons.length > 0 || customPanels.length > 0) && (
        <nav
          className="sidebar__section sidebar__section--nav"
          aria-label="Workbench"
          data-collapsed={workbenchCollapsed ? "true" : undefined}
        >
          <div className="sidebar__nav-bar">
            <button
              type="button"
              className="sidebar__sec-head sidebar__sec-head--button sidebar__nav-head cc-reveal-host"
              aria-expanded={!workbenchCollapsed}
              aria-describedby={workbenchCollapsed && workbenchAttention ? `${navDescriptionId}-workbench` : undefined}
              ref={workbenchToggle}
              data-testid="sidebar-workbench-toggle"
              onClick={toggleWorkbench}
            >
              <span className="sidebar__sec-label">Workbench</span>
              {workbenchCollapsed && workbenchAttention ? (
                <span className="sidebar__navbadge" data-tone={workbenchAttention.tone} aria-hidden="true">
                  <StatusMark tone={workbenchAttention.tone} />
                  {workbenchAttention.count}
                </span>
              ) : null}
              <span className="sidebar__sec-spacer" />
              <span className="sidebar__sec-chevron cc-reveal" aria-hidden="true" data-testid="sidebar-section-collapse:workbench">
                <Icon name="i-chevron" />
              </span>
            </button>
            {!workbenchCollapsed && (
              <WorkbenchScroll
                listRef={workbenchList}
                toggleRef={workbenchToggle}
                count={navKinds.length + customPanels.length + customSidebarButtons.length}
              />
            )}
          </div>
          {workbenchCollapsed && workbenchAttention ? (
            <span id={`${navDescriptionId}-workbench`} hidden>
              {workbenchAttention.count} {workbenchAttention.count === 1 ? "thing needs" : "things need"} attention
            </span>
          ) : null}
          {workbenchCollapsed ? null : (
            <div className="sidebar__navlist" ref={workbenchList} onKeyDown={moveWorkbenchFocus}>
              {navKinds.map((kind) => {
                const attention = attentionByKind[kind];
                const descriptionId = `${navDescriptionId}-${kind}`;
                const active = activeControl === kind;
                return (
                  <React.Fragment key={kind}>
                    <button
                      type="button"
                      {...navItemProps(active)}
                      aria-describedby={attention ? descriptionId : undefined}
                      onClick={() => onOpenControl(kind)}
                      data-testid={`nav:${kind}`}
                    >
                      <Icon name={NAV_ICON[kind]} className="sidebar__navicon" />
                      <span className="sidebar__navlabel">{NAV_LABEL[kind]}</span>
                      {attention ? (
                        <span
                          className="sidebar__navbadge"
                          data-tone={attention.tone}
                          data-testid={`nav-badge:${kind}`}
                          title={attention.description}
                          aria-hidden="true"
                        >
                          <StatusMark tone={attention.tone} />
                          {attention.count}
                        </span>
                      ) : null}
                    </button>
                    {attention ? <span id={descriptionId} hidden>{attention.description}</span> : null}
                  </React.Fragment>
                );
              })}
              {customPanels.map((panel) => (
                <button
                  key={panel.id}
                  type="button"
                  {...navItemProps(activeCustomPanelId === panel.id)}
                  title={panel.title}
                  data-testid={`nav-custom-panel:${panel.id}`}
                  onClick={() => onOpenCustomPanel?.(panel.id)}
                >
                  <Icon name="i-cube" className="sidebar__navicon" />
                  <span className="sidebar__navlabel">{panel.title}</span>
                </button>
              ))}
              {customSidebarButtons.map((button) => {
                if (button.panel) {
                  if (!operatorPanelPath(button.panel) || !onOpenOperatorPanel) return null;
                  return (
                    <button
                      key={button.id}
                      type="button"
                      {...navItemProps(activeOperatorPanelId === button.id)}
                      onClick={() => onOpenOperatorPanel(button.id)}
                      data-testid={`nav-panel:${button.id}`}
                      title={button.label}
                    >
                      <Icon name="i-open" className="sidebar__navicon" />
                      <span className="sidebar__navlabel">{button.label}</span>
                    </button>
                  );
                }
                const control = normalizeNavKind(button.control);
                if (control) {
                  return (
                    <button
                      key={button.id}
                      type="button"
                      className="sidebar__navitem"
                      onClick={() => onOpenControl(control)}
                      data-testid={`nav-custom:${button.id}`}
                      title={button.label}
                    >
                      <Icon name={NAV_ICON[control]} className="sidebar__navicon" />
                      <span className="sidebar__navlabel">{button.label}</span>
                    </button>
                  );
                }
                if (button.href) {
                  const safeHref = safeConsoleHref(button.href);
                  if (!safeHref) {
                    return null;
                  }
                  const target = button.target || undefined;
                  const rel = target === "_blank" ? "noopener noreferrer" : undefined;
                  return (
                    <a
                      key={button.id}
                      className="sidebar__navitem"
                      href={safeHref}
                      target={target}
                      rel={rel}
                      data-testid={`nav-custom:${button.id}`}
                      title={button.label}
                    >
                      <Icon name="i-link" className="sidebar__navicon" />
                      <span className="sidebar__navlabel">{button.label}</span>
                    </a>
                  );
                }
                return null;
              })}
            </div>
          )}
        </nav>
      )}

      {/* Keep the view menu visible when agent types are available or a
          filter is applied. Simple rosters reveal it on hover or focus. */}
      <div className="sidebar__head cc-reveal-host">
        <div className="sidebar__mast">
          <div className="sidebar__mast-text" data-filtered={!viewIsDefault || undefined}>
            <div className="sidebar__mast-title">Roster</div>
            <div
              className="sidebar__mast-sub"
              title={viewIsDefault ? undefined : [mastNumbers + mastUnit, ...viewSummary].join(" · ")}
            >
              <span className="sidebar__mast-count" data-testid="sidebar-agent-count">
                {mastNumbers}<span className="sidebar__mast-unit">{mastUnit}</span>
              </span>
              {viewIsDefault ? null : (
                <div className="sidebar__view-choice">
                  <button
                    type="button"
                    className="sidebar__view-summary"
                    aria-haspopup="dialog"
                    aria-expanded={viewMenuOpen}
                    aria-controls={viewMenuOpen ? viewMenuId : undefined}
                    aria-label={`Roster view: ${viewSummary.join(", ")}. Change the view`}
                    data-testid="sidebar-view-summary"
                    onClick={() => setViewMenuOpen(true)}
                  >
                    <span className="sidebar__view-sep" aria-hidden="true"> · </span>{viewSummary.join(" · ")}
                  </button>
                  <IconButton
                    label="Reset roster view"
                    glyph="close"
                    size="sm"
                    quiet
                    className="sidebar__view-reset"
                    data-testid="sidebar-view-reset"
                    onClick={() => {
                      resetView();
                      viewTriggerRef.current?.focus();
                    }}
                  />
                </div>
              )}
            </div>
          </div>
          <IconButton
            ref={viewTriggerRef}
            label="Roster view options"
            glyph="ellipsis"
            size="sm"
            quiet
            reveal={viewIsDefault && !agentTypes.length}
            badge={!viewIsDefault}
            aria-haspopup="dialog"
            aria-expanded={viewMenuOpen}
            aria-controls={viewMenuOpen ? viewMenuId : undefined}
            className="sidebar__view-trigger"
            data-testid="sidebar-view-menu"
            data-customized={viewIsDefault ? undefined : "true"}
            onClick={() => setViewMenuOpen((open) => !open)}
          />
          <ViewOptions
            open={viewMenuOpen}
            anchorRef={viewTriggerRef}
            onClose={() => setViewMenuOpen(false)}
            ariaLabel="Roster view"
            width={agentTypes.length ? 280 : undefined}
            controls={viewControls}
            onReset={resetView}
            resetDisabled={viewIsDefault}
            resetTestId="sidebar-view-options-reset"
            hint={multipleMobs && onSelectMob ? (
              // The mob choice, under every grouping: All mobs, or one mob
              // with the mobs nested under it, in tree order.
              <SelectField
                label="Mob"
                value={chosenMob?.mobId ?? ""}
                options={[
                  { value: "", label: "All mobs" },
                  ...mobTree.map((mob) => ({
                    value: mob.mobId,
                    label: `${"\u00a0\u00a0".repeat(Math.min(mob.depth, MOB_INDENT_CAP))}${mobFullName(mob)}`,
                  })),
                ]}
                onChange={(value) => onSelectMob(value || null)}
                className="sidebar__view-mob"
                testId="sidebar-view-mob"
              />
            ) : undefined}
            id={viewMenuId}
            testId="sidebar-view-options"
            className="sidebar__view-options"
          />
        </div>
        <div className="sidebar__search">
          <SearchField
            ref={searchRef}
            label="Search agents"
            placeholder="Search agents"
            value={q}
            onChange={setQ}
            onKeyDown={handleRosterKeys}
            shortcut="/"
            aria-keyshortcuts="/"
            testId="sidebar-search"
          />
        </div>
      </div>

      <div
        className="sidebar__virtual-list"
        ref={listRef}
        onFocusCapture={event => {
          const element = event.target;
          const index = Number(element.closest<HTMLElement>("[data-roster-index]")?.dataset.rosterIndex);
          const row = virtualRows[index];
          focusedAgent.current = element.matches(".agent") && row?.kind === "agent"
            ? { key: row.key, element, index } : null;
        }}
        onBlurCapture={event => {
          const focused = focusedAgent.current;
          if (!focused || focused.element !== event.target) return;
          // A removal may fire blur before the layout effect can recover focus.
          queueMicrotask(() => {
            if (focusedAgent.current === focused) focusedAgent.current = null;
          });
        }}
        onKeyDown={handleRosterKeys}
        onScroll={(event) => setScrollTop(event.currentTarget.scrollTop, true)}
        data-testid="sidebar-agent-list"
      >
        {filtered.length === 0 && (searchActive || chosenMob) ? (
          // Nothing to list: the search or the filter matches no agent, in
          // the chosen mob when one is chosen. The roster says which mob it
          // looked in and how many matches the other mobs hold, and offers
          // the other mobs beside clearing every filter.
          <div className="sidebar__empty sidebar__empty--filtered" role="status" data-testid="sidebar-empty-filtered">
            <span>
              {chosenMob
                ? `${searchActive ? "No matching agents" : "No agents"} in ${mobFullName(chosenMob)}.`
                : "No matching agents."}
              {matchesInOtherMobs > 0 ? ` ${matchesInOtherMobs} in other mobs.` : ""}
            </span>
            {hiddenMatches > 0 ? (
              <button
                type="button"
                className="sidebar__empty-clear"
                data-testid="sidebar-reveal-matches"
                onClick={() => {
                  setTypeFilter("all");
                  setActivityFilter("all");
                  searchRef.current?.focus();
                }}
              >
                Show {agentCountText(hiddenMatches)} hidden by filters
              </button>
            ) : null}
            {chosenMob && onSelectMob ? (
              <button
                type="button"
                className="sidebar__empty-clear"
                data-testid="sidebar-search-all-mobs"
                onClick={() => onSelectMob(null)}
              >
                {searchActive ? "Search all mobs" : "Show all mobs"}
              </button>
            ) : null}
            {searchActive ? (
              <button
                type="button"
                className="sidebar__empty-clear"
                data-testid="sidebar-clear-filters"
                onClick={() => {
                  setQ("");
                  setActivityFilter("all");
                  setTypeFilter("all");
                  if (chosenMob) onSelectMob?.(null);
                  searchRef.current?.focus();
                }}
              >
                Clear filters
              </button>
            ) : null}
          </div>
        ) : null}
        <div
          className="sidebar__virtual-space"
          data-many-live={liveMarks > ROSTER_PULSE_LIMIT || undefined}
          style={{ height: `${virtualOffsets.total}px` }}
        >
          {visibleRows.map((row, index) => {
            const rowIndex = visibleRange.start + index;
            const top = virtualOffsets.offsets[rowIndex] || 0;
            const height = virtualRowHeight(row, density);
            return (
              <div
                className={`sidebar__virtual-row sidebar__virtual-row--${row.kind}`}
                key={row.key}
                data-roster-index={rowIndex}
                style={{
                  transform: `translateY(${top}px)`,
                  height: `${height}px`,
                  ...(row.kind === "agent" && mobIndentByBucket.get(row.bucket)
                    ? { "--sidebar-mob-indent": `${mobIndentByBucket.get(row.bucket)}px` }
                    : {}),
                } as React.CSSProperties}
              >
                {row.kind === "section" && row.mob ? (
                  renderMobSection(row, row.mob)
                ) : row.kind === "section" ? (
                  <div
                    className="sidebar__section"
                    data-collapsed={row.collapsed ? "true" : undefined}
                    data-pinned={row.pinned ? "true" : undefined}
                    data-drag-over={dragOverOrder?.kind === "section" && dragOverOrder.id === row.bucket ? dragOverOrder.where : undefined}
                  >
                    <button
                      type="button"
                      className={`sidebar__sec-head sidebar__sec-head--button cc-reveal-host ${row.reorderable ? "sidebar__order-target" : ""}`}
                      aria-expanded={!row.collapsed}
                      aria-keyshortcuts={row.reorderable ? "Alt+ArrowUp Alt+ArrowDown" : undefined}
                      data-sidebar-order-kind={row.reorderable ? "section" : undefined}
                      data-sidebar-order-id={row.reorderable ? row.bucket : undefined}
                      data-reorderable={row.reorderable ? "true" : undefined}
                      onPointerDown={row.reorderable ? (event) => beginPointerOrderDrag(event, { kind: "section", id: row.bucket }) : undefined}
                      onKeyDown={row.reorderable ? (event) => handleSectionOrderKeyDown(event, row.bucket) : undefined}
                      onClick={() => {
                        if (suppressOrderClickRef.current) return;
                        const collapseKey = row.collapseKey ?? row.bucket;
                        setCollapsedSections((current) => {
                          const next = new Set(current);
                          if (next.has(collapseKey)) next.delete(collapseKey);
                          else next.add(collapseKey);
                          writeSidebarStringSet(localSidebarStorage(), sectionCollapseStorageKey, next);
                          return next;
                        });
                      }}
                      data-testid={`sidebar-section-toggle:${row.bucket}`}
                    >
                      <span className="sidebar__sec-label">{row.bucket}</span>
                      <span className="sidebar__sec-count">{row.count}</span>
                      <span className="sidebar__sec-spacer" />
                      <span
                        className="sidebar__sec-chevron cc-reveal"
                        aria-hidden="true"
                        data-testid={`sidebar-section-collapse:${row.bucket}`}
                      >
                        <Icon name="i-chevron" />
                      </span>
                    </button>
                  </div>
                ) : row.kind === "empty" ? (
                  <div className="sidebar__empty" data-testid={`sidebar-section-empty:${row.bucket}`}>
                    {row.sectionConfig?.empty_title ? <span className="sidebar__empty-title">{row.sectionConfig.empty_title}</span> : null}
                    <span>{row.sectionConfig?.empty_text || "No agents in this section."}</span>
                  </div>
                ) : row.kind === "subgroup" ? (
                  <button
                    type="button"
                    className={`sidebar__subgroup sidebar__subgroup--button ${row.reorderable ? "sidebar__order-target" : ""}`}
                    data-collapsed={row.collapsed ? "true" : undefined}
                    data-drag-over={dragOverOrder?.kind === "subgroup" && dragOverOrder.id === row.storageKey ? dragOverOrder.where : undefined}
                    aria-expanded={!row.collapsed}
                    aria-keyshortcuts={row.reorderable ? "Alt+ArrowUp Alt+ArrowDown" : undefined}
                    data-sidebar-order-kind={row.reorderable ? "subgroup" : undefined}
                    data-sidebar-order-id={row.reorderable ? row.storageKey : undefined}
                    data-sidebar-order-bucket={row.reorderable ? row.bucket : undefined}
                    data-reorderable={row.reorderable ? "true" : undefined}
                    data-testid={`sidebar-subgroup-toggle:${row.bucket}:${row.label}`}
                    onPointerDown={row.reorderable ? (event) => beginPointerOrderDrag(event, { kind: "subgroup", id: row.storageKey, bucket: row.bucket }) : undefined}
                    onKeyDown={row.reorderable ? (event) => handleSubgroupOrderKeyDown(event, row.storageKey, row.bucket) : undefined}
                    onClick={() => {
                      if (suppressOrderClickRef.current) return;
                      setCollapsedSubgroups((current) => {
                        const next = new Set(current);
                        if (next.has(row.storageKey)) next.delete(row.storageKey);
                        else next.add(row.storageKey);
                        writeSidebarStringSet(localSidebarStorage(), subgroupCollapseStorageKey, next);
                        return next;
                      });
                    }}
                  >
                    <span>{row.label}</span>
                    <span className="sidebar__sec-spacer" />
                    <span className="sidebar__sec-count">{row.count}</span>
                  </button>
                ) : (
                  renderAgentRow({
                    row: row.row,
                    shortActions,
                    branches: branches[rowIndex]!,
                    selectedMemberId,
                    grouping,
                    pinnedAgentIds,
                    onSelect: selectUnlessDropped,
                    onTogglePinnedAgent: onTogglePinnedAgent && ((agent) => {
                      pendingOrderFocusRef.current = { kind: "pin", id: agent.member_id, index: rowIndex };
                      // Use the complete filtered family, including unmounted
                      // descendants, with the current view's mob boundaries.
                      onTogglePinnedAgent(agent, familyPinIds(agent, Array.from(grouped.values()).flat()));
                    }),
                    lastActivityMs: liveActivity.get(row.row.agent.member_id),
                    activity: agentActivitySeries(ledger, row.row.agent.identity || row.row.agent.member_id, ledger.nowMs),
                    status: statuses[index]!,
                    reorder: {
                      container: row.container,
                      enabled: agentReorderBlocked === null && (agentSiblingCounts.get(row.container) || 0) > 1,
                      dragging: draggingOrder?.kind === "agent"
                        && draggingOrder.container === row.container
                        && draggingOrder.id === sidebarAgentOrderKey(row.row.agent),
                      dragOver: dragOverOrder?.kind === "agent" && dragOverOrder.indicatorId === row.key
                        ? dragOverOrder.where
                        : undefined,
                      onGripPointerDown: (event) => beginPointerOrderDrag(event, {
                        kind: "agent",
                        id: sidebarAgentOrderKey(row.row.agent),
                        container: row.container,
                      }),
                      onKeyDown: (event) => handleAgentOrderKeyDown(event, row),
                    },
                  })
                )}
              </div>
            );
          })}
        </div>
      </div>
      {dragPreview && dragPreviewRows.length > 0 ? (
        <div
          className="sidebar__drag-preview"
          data-testid="sidebar-drag-preview"
          style={{
            width: `${Math.max(160, dragPreview.width)}px`,
            transform: `translate3d(${dragPreview.x + 12}px, ${dragPreview.y + 12}px, 0)`,
          }}
          aria-hidden="true"
        >
          {renderSidebarDragPreviewRows(dragPreviewRows)}
        </div>
      ) : null}
    </aside>
  );
});
