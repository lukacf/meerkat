import { compareDisplayNames } from "../../../packages/console-core/src/display-order";
import React from "react";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import { RosterWindow } from "./roster-window";
import { SearchPicker } from "../../../packages/console-components/src/panel-kit/search-picker";
import type { ConsoleAgent, ConsoleAgentListConfig } from "../types";
import { agentDisplayTitle, responsePhaseWords } from "../lib/agents";
import { peerDirectory, type FindPeer } from "../lib/agent-peers";
import { AgentConnections } from "./AgentConnections";
import { resetOffered, restartOffered } from "../lib/side-chat";
import { agentSectionRuleFor, displayAgentGroup, orderSections, spawnChain, type AgentSectionRule } from "../lib/agent-buckets";
import {
  AGENT_TYPE_NAMES as TYPE_NAMES, agentHealth, agentHealthAndWorking, agentParentReference, agentStateWord as stateWord,
  distinctAgentGroup, isAgentRetired as isRetired, isAgentWorking as isWorking,
  type AgentHealth, type AgentTypeFilter as Membership,
} from "../lib/agent-status";
import { useActivityLedger, type ActivityLedgerReader } from "../lib/activity-ledger";
import {
  HOUR_MS,
  agentActivity,
  agentKey,
  agentNowLine,
  countWords,
  hourCeiling,
  hourLabel,
  localDayStart,
  seriesWords,
  type AgentActivity,
  type AgentNowLine,
} from "../lib/agent-activity";
import { useMeasuredWidth } from "../lib/use-element-width";
import { LifecycleConfirm, type ConfirmedLifecycleAction } from "./LifecycleConfirm";
import { agentIdentityControls, agentShownName, waitsForItsHost, type AgentIdentityControls } from "../lib/identity-changes";
import type { IdentityChangesApi } from "../lib/use-identity-changes";
import { editableTeam } from "../lib/team-instructions";
import { TeamInstructions } from "./TeamInstructions";
import {
  AgentChangeButtons,
  AgentChangePanel,
  ArchivedAgents,
  NewAgentForm,
  PendingIdentityRequests,
  type OpenAgentChange,
} from "./IdentityChangePanels";
import {
  ActivityBars,
  AgentAvatar,
  AgentName,
  BarcodeLegend,
  BarcodeMeter,
  Button,
  DetailDrawer,
  DrawerLayout,
  DrawerSection,
  EmptyState,
  EntityCard,
  EntityRow,
  FigureTile,
  FilterBar,
  GlanceStrip,
  HeatStrip,
  IconButton,
  KeyValueList,
  KitGlyph,
  PanelHeader,
  PanelShell,
  RelativeTime,
  SegmentedControl,
  SelectField,
  StatusMark,
  StatusPill,
  TechnicalId,
  cx,
  humanizeEnum,
  joinMeta,
  plural,
  standardPanelMenu,
  useConsoleNavigation,
  usePanelDensity,
  usePanelPreference,
  useShowTechnicalIds,
  type FilterChipProps,
  type SegmentOption,
  type SummaryFact,
  type Tone,
} from "../../../packages/console-components/src/panel-kit";

interface RosterPanelProps {
  agents: ConsoleAgent[];
  /** The host may already have formatted this row for its name directory. */
  preparedName?: (agent: ConsoleAgent, index: number) => string | undefined;
  selectedMemberId?: string;
  onSelect: (agent: ConsoleAgent) => void;
  onChat: (agent: ConsoleAgent) => void;
  onDetails: (agent: ConsoleAgent) => void;
  onLifecycle: (identity: string, method: "meta/retire" | "meta/respawn" | "meta/reset") => void;
  canResetLifecycle?: boolean;
  actionLabels?: {
    chat?: string;
    inspect?: string;
    respawn?: string;
    retire?: string;
    reset?: string;
  };
  actionVisibility?: {
    chat?: boolean;
    inspect?: boolean;
    respawn?: boolean;
    retire?: boolean;
    reset?: boolean;
  };
  /** A fixed clock (tests, the gallery). */
  now?: () => number;
  /** The agent whose drawer is open when the panel first shows (the gallery). */
  defaultOpenMemberId?: string;
  /** helper identity -> the identity that started it (from the topology read;
   * the live snapshot drops `spawned_by`). */
  lineage?: Readonly<Record<string, string>>;
  /** The console's `agent_list` configuration: its `group_by` selectors,
   * fallback group and section order section the roster as they section the
   * sidebar and the topology. */
  agentListConfig?: ConsoleAgentListConfig | null;
  /** Changes of the team's long-term agents (New agent, Edit, Archive,
   * Unarchive, Remove), where the gateway serves them to this viewer. */
  identityChanges?: IdentityChangesApi | null;
}

/** The change of an agent the roster has open: its own drawer, which stays
 * when the change takes the agent out of the roster. */
interface RosterAgentChange {
  name: string;
  displayName: string;
  change: OpenAgentChange;
  controls: Pick<AgentIdentityControls, "archive">;
  /** The agent still waits for its host: it never started. */
  waiting?: boolean;
  /** The agent is archived already: it left the team at its archive. */
  archived?: boolean;
}

const AGENT_CHANGE_WORDS: Record<OpenAgentChange, string> = {
  edit: "Edit",
  archive: "Archive",
  unarchive: "Unarchive",
  remove: "Remove",
};

/** A roster section: the one section rule's answer (agent-buckets.ts). */
type Bucket = string;
/** A glance figure's filter: who is working, idle, or needs attention. */
type StateFilter = "working" | "idle" | "attention";
export type RosterView = "cards" | "list";
type RosterViewChoice = "auto" | RosterView;
const ROSTER_VIEW_CHOICES: readonly RosterViewChoice[] = ["auto", "cards", "list"];

/** From this pane width the roster shows cards unless someone chose. */
export const ROSTER_CARDS_MIN_WIDTH = 720;
/** The same problems and priority as the status pill. */
export function rosterHealthChip(agent: ConsoleAgent): { label: string; tone: Tone } | null {
  const health = agentHealth(agent);
  return health.problem ? { label: health.word, tone: health.tone } : null;
}

export function rosterDotTone(agent: ConsoleAgent): Tone {
  if (isRetired(agent)) return "neutral";
  const chip = rosterHealthChip(agent);
  if (chip) return chip.tone;
  const state = stateWord(agent);
  if (state === "active" || isWorking(agent)) return "ok";
  return "neutral";
}

/** What the agent is doing, in words: "writing a reply", "idle", "retired". */
export function rosterActivity(agent: ConsoleAgent): string {
  const state = stateWord(agent);
  if (state === "retiring") return "retiring";
  if (isRetired(agent)) return "retired";
  if (state === "broken") return "needs attention";
  if (state === "needs_repair") return "needs repair";
  // A wedged agent still has its run open; it is stuck, not working.
  if (agent.progress?.health === "wedged") return "stalled";
  const phase = responsePhaseWords(agent.response_phase);
  if (phase) return phase;
  const progress = agent.progress;
  if (progress?.run_state === "run_open") {
    return progress.in_flight_work > 1 ? `working on ${progress.in_flight_work} tasks` : "working";
  }
  if (progress?.run_state === "idle") return "idle";
  return state === "active" ? "ready" : "";
}

/**
 * The status pill of a roster card or row: a health problem first, then
 * Working (live), Retired, Not observed, Idle, else the member state.
 */
export function rosterStatus(health: AgentHealth, agent: ConsoleAgent, working: boolean): { word: string; tone: Tone } {
  if (health.problem || health.kind === "retired" || health.kind === "retiring") {
    return { word: health.word, tone: health.tone };
  }
  if (working) return { word: "Working", tone: "live" };
  if (health.kind === "unobserved") return { word: health.word, tone: "locked" };
  if (agent.progress?.run_state === "idle" || agent.response_phase === null) return { word: "Idle", tone: "neutral" };
  const state = stateWord(agent);
  return { word: state ? humanizeEnum(state) : "Ready", tone: state === "active" || !state ? "ok" : "neutral" };
}

function roleWords(agent: ConsoleAgent): string {
  return humanizeEnum(agent.role || agent.kind || "");
}

/** Role and group in words, the group left out where it only repeats the
 * role ("Coordinator · Coordinators") or the section the card sits in. */
export function roleAndGroup(agent: ConsoleAgent, section?: string): string {
  const role = roleWords(agent);
  const group = humanizeEnum(displayAgentGroup(agent) || "");
  return joinMeta(role, distinctAgentGroup(role, group, section));
}

function lastChange(agent: ConsoleAgent): { words: string; at: number | null } {
  const progress = agent.progress;
  const at = progress && progress.last_progress_at_ms > 0 ? progress.last_progress_at_ms : null;
  // A stalled agent is stuck, not working: name only when it last moved.
  if (progress?.health === "wedged") return { words: at ? "Last progress" : "", at };
  switch (progress?.last_progress_event) {
    case "execution_advanced":
      return { words: "Made progress", at };
    case "became_idle":
      return { words: "Finished and went idle", at };
    case "became_busy":
      return { words: "Started working", at };
    default:
      return { words: at ? "Last seen" : "", at };
  }
}

function peerKey(peer: unknown): string {
  if (typeof peer === "string") return peer.trim();
  if (peer && typeof peer === "object") {
    const record = peer as Record<string, unknown>;
    const value = record.identity ?? record.member_id ?? record.id ?? record.label ?? record.display_name ?? record.name;
    if (typeof value === "string") return value.trim();
  }
  return "";
}

/** Who started a helper: the topology's lineage, else the agent's own label. */
function spawnedByOf(agent: ConsoleAgent, lineage?: Readonly<Record<string, string>>): string {
  return (lineage?.[agentKey(agent)] || agent.labels?.spawned_by || "").trim();
}

/** Resolve each family's first selector match from the root down. A root's
 * default group can still be replaced by a match on a descendant. */
function rosterSectionLookup(rule: AgentSectionRule, parentOf: (id: string) => ConsoleAgent | undefined) {
  type Placement = { bucket: string; matched: boolean };
  // Different rows can share a member id but have different selector values.
  const placements = new Map<ConsoleAgent, Placement | null>();
  return (agent: ConsoleAgent): string => {
    const path: ConsoleAgent[] = [];
    let current = agent;
    let placement = placements.get(current);
    while (placement === undefined) {
      const parent = parentOf(current.member_id);
      if (!parent) {
        if (!path.length) return rule.sectionOf([agent]);
        const match = rule.selectedGroup(current);
        placement = { bucket: match ?? rule.sectionOf([current]), matched: match !== null };
        placements.set(current, placement);
        break;
      }
      placements.set(current, null);
      path.push(current);
      current = parent;
      placement = placements.get(current);
    }
    // Reaching an unresolved row means a cycle. Leave its path marked so
    // each starting row keeps spawnChain's own first-repeat boundary.
    if (placement === null) return rule.sectionOf(spawnChain(agent, parentOf));
    while (path.length) {
      const child = path.pop()!;
      if (!placement.matched) {
        const match = rule.selectedGroup(child);
        if (match !== null) placement = { bucket: match, matched: true };
      }
      placements.set(child, placement);
    }
    return placement.bucket;
  };
}

/** Fields shared by the filters and the virtual window. */
interface RosterMember {
  index: number;
  agent: ConsoleAgent;
  key: string;
  name: string;
  bucket: Bucket;
  retired: boolean;
  ownerState: RosterState;
  /** Canonical parent key for helpers and side chats, empty on long-lived agents. */
  parent: string;
  /** The agent that started this helper, when known. */
  spawnedBy: string;
}

interface RosterState {
  health: AgentHealth;
  working: boolean;
}

interface RosterDetails extends RosterMember, RosterState {
  status: { word: string; tone: Tone };
  activity: AgentActivity;
  now: AgentNowLine;
  peers: string[];
}

// The owner snapshot is stable until the directory changes. Only an open
// run in the ledger can change either rule's result between snapshots.
function rosterState(agent: ConsoleAgent, openRun: boolean): RosterState {
  return agentHealthAndWorking(agent, { openRun });
}

// Count the whole team, including offscreen members. Keep this separate
// from the directory so live updates can reuse the virtual row layout.
function rosterActivitySummary(directory: RosterMember[], ledger: ActivityLedgerReader) {
  let members = 0, working = 0, problems = 0, critical = 0, idle = 0;
  let helpers = 0, workingLongLived = 0, degradedCount = 0, repairCount = 0, brokenCount = 0;
  const states = directory.map(({ agent, key, retired, parent, ownerState }) => {
    const state = key && ledger.hasOpenRun(key) ? rosterState(agent, true) : ownerState;
    const { health, working: busy } = state;
    if (!retired) {
      members++;
      if (parent) helpers++;
      if (busy) {
        working++;
        if (!parent) workingLongLived++;
      } else if (!health.problem) idle++;
      if (health.problem) {
        problems++;
        if (health.tone === "crit") critical++;
        if (health.kind === "degraded") degradedCount++;
        if (health.kind === "needs_repair") repairCount++;
        if (health.kind === "broken") brokenCount++;
      }
    }
    return state;
  });
  return { states, members, working, problems, critical, idle, helpers, workingLongLived, degradedCount, repairCount, brokenCount };
}

function rosterDetails(entry: RosterMember, state: RosterState, ledger: ActivityLedgerReader, nowMs: number): RosterDetails {
  const { agent } = entry;
  const activity = agentActivity(ledger, agent, nowMs);
  return {
    ...entry,
    ...state,
    status: rosterStatus(state.health, agent, state.working),
    activity,
    now: agentNowLine(agent, activity, nowMs),
    peers: [...new Set((agent.wired_to || []).map(peerKey).filter(Boolean))],
  };
}

function matchesState(entry: RosterState, filter: StateFilter): boolean {
  if (filter === "working") return entry.working;
  if (filter === "attention") return entry.health.problem;
  return !entry.working && !entry.health.problem;
}

const STATE_FILTER_WORDS: Record<StateFilter, { label: string; tone?: Tone }> = {
  working: { label: "Working", tone: "live" },
  idle: { label: "Idle" },
  attention: { label: "Needs attention", tone: "warn" },
};

const subscribeNothing = () => () => undefined;

export function RosterPanel({
  agents,
  preparedName,
  selectedMemberId,
  onSelect,
  onChat,
  onDetails,
  onLifecycle,
  canResetLifecycle = false,
  actionLabels,
  actionVisibility,
  now,
  defaultOpenMemberId,
  lineage,
  agentListConfig,
  identityChanges,
}: RosterPanelProps): React.JSX.Element {
  const [form, setForm] = React.useState<"create" | "team" | null>(null);
  const teamOffered = React.useMemo(() => Boolean(identityChanges && editableTeam(agents, identityChanges).size), [identityChanges, agents]);
  const [agentChange, setAgentChange] = React.useState<RosterAgentChange | null>(null);
  const ledger = useActivityLedger({ tickMs: 30_000 });
  const nowMs = now ? now() : ledger.nowMs;
  const navigation = useConsoleNavigation();
  const [density, setDensity] = usePanelDensity("roster");
  const [showIds, setShowIds] = useShowTechnicalIds("roster");
  const [viewChoice, setViewChoice] = usePanelPreference<RosterViewChoice>("meta-console-roster-view", "auto", ROSTER_VIEW_CHOICES);
  const [measureRef, width, measured] = useMeasuredWidth<HTMLDivElement>();
  const view: RosterView = viewChoice === "auto" ? (width >= ROSTER_CARDS_MIN_WIDTH ? "cards" : "list") : viewChoice;
  const [query, setQuery] = React.useState("");
  const [group, setGroup] = React.useState<Bucket>("");
  const [filtersOpen, setFiltersOpen] = React.useState(false);
  const [membership, setMembership] = React.useState<Membership>("all");
  const [parent, setParent] = React.useState("");
  const [stateFilter, setStateFilter] = React.useState<StateFilter | null>(null);
  const [sel, setSel] = React.useState<string>(defaultOpenMemberId || selectedMemberId || "");
  const [detailOpen, setDetailOpen] = React.useState(Boolean(defaultOpenMemberId));
  React.useEffect(() => {
    if (selectedMemberId) setSel(selectedMemberId);
  }, [selectedMemberId]);

  // Keep the directory stable across ledger updates. Each agent's
  // section comes from the one section rule the sidebar and the topology use,
  // over its spawn chain (a helper is listed with the agent that started it).
  const sectionRule = agentSectionRuleFor(agentListConfig);
  const findPeer = React.useMemo(() => peerDirectory(agents), [agents]);
  const directory = React.useMemo<RosterMember[]>(() => {
    // Without a spawn or side-chat parent, every member is its own
    // section root and no parent references need resolving.
    const hasParents = agents.some((agent) => agentParentReference(agent, spawnedByOf(agent, lineage)));
    const byReference = new Map<string, ConsoleAgent>();
    const byMember = new Map<string, ConsoleAgent>();
    if (hasParents) {
      for (const agent of agents) {
        byMember.set(agent.member_id, agent);
        for (const reference of [agentKey(agent), agent.member_id, agent.identity]) {
          if (reference && !byReference.has(reference)) byReference.set(reference, agent);
        }
      }
    }
    const parentOf = (memberId: string) => {
      const agent = byMember.get(memberId);
      const parent = agent ? byReference.get(spawnedByOf(agent, lineage)) : undefined;
      return parent && parent.member_id !== memberId ? parent : undefined;
    };
    const sectionOf = rosterSectionLookup(sectionRule, parentOf);
    return agents.map((agent, index) => {
      const spawnedBy = hasParents ? spawnedByOf(agent, lineage) : "";
      const parent = hasParents ? agentParentReference(agent, spawnedBy) : "";
      const knownParent = parent && byReference.get(parent);
      const ownerState = rosterState(agent, false);
      return {
        index,
        agent,
        key: agentKey(agent),
        name: preparedName?.(agent, index) ?? agentDisplayTitle(agent),
        bucket: hasParents ? sectionOf(agent) : sectionRule.sectionOf([agent]),
        retired: ownerState.health.kind === "retired" || ownerState.health.kind === "retiring",
        ownerState,
        parent: knownParent ? agentKey(knownParent) : parent,
        spawnedBy,
      };
    });
  }, [agents, preparedName, lineage, sectionRule]);

  const buckets = React.useMemo(() => {
    const counts = new Map<Bucket, number>();
    for (const entry of directory) counts.set(entry.bucket, (counts.get(entry.bucket) || 0) + 1);
    return orderSections(counts.keys(), sectionRule.order).map((bucket) => ({ bucket, count: counts.get(bucket) || 0 }));
  }, [directory, sectionRule]);

  const {
    states, members, working, problems, critical, idle, helpers, workingLongLived, degradedCount, repairCount, brokenCount,
  } = React.useMemo(() => rosterActivitySummary(directory, ledger), [directory, ledger]);
  const filterStates = stateFilter ? states : null;
  const searching = Boolean(query.trim());
  const searchIndex = React.useMemo(() => searching ? directory.map(({ agent, name, bucket }) =>
    `${name} ${agent.label} ${agent.role || ""} ${agent.kind || ""} ${agent.group || ""} ${agent.presentation_group || ""} ${bucket} ${agent.labels?.console_group || ""} ${agent.labels?.group || ""} ${agent.member_id} ${agent.identity || ""}`.toLowerCase(),
  ) : null, [directory, searching]);

  const rows = React.useMemo(() => {
    if (!searchIndex && membership === "all" && !group && !stateFilter) return directory;
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    return directory.filter((entry, index) => {
      if (membership === "retired" && !entry.retired) return false;
      if (membership === "long-lived" && (entry.retired || entry.parent)) return false;
      if (membership === "helpers" && (entry.retired || !entry.parent || (parent && parent !== entry.parent))) return false;
      if (group && entry.bucket !== group) return false;
      if (stateFilter && filterStates && (entry.retired || !matchesState(filterStates[index], stateFilter))) return false;
      return !searchIndex || words.every(word => searchIndex[index].includes(word));
    });
  }, [directory, query, searchIndex, group, stateFilter, filterStates, membership, parent]);

  const warning = problems - critical;
  const stalledCount = critical - brokenCount;
  const retiredCount = directory.length - members;
  const longLived = members - helpers;
  const teamEnd = hourCeiling(nowMs);
  const teamTurnsToday = React.useMemo(
    () => ledger.totals(null, { sinceMs: localDayStart(nowMs), untilMs: nowMs }).turnsStarted,
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [ledger.version, Math.floor(nowMs / 60_000)],
  );
  const teamTurns = React.useMemo(
    () => ledger.series(null, "turnsStarted", { bins: 24, binMs: HOUR_MS, endMs: teamEnd }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [ledger.version, teamEnd],
  );

  const active = React.useMemo(() => directory.find(entry => entry.agent.member_id === sel), [directory, sel]);
  const detailsFor = (member: RosterMember) => rosterDetails(member, states[member.index], ledger, nowMs);

  const select = (agent: ConsoleAgent) => {
    setSel(agent.member_id);
    setDetailOpen(true);
    setForm(null);
    setAgentChange(null);
    onSelect(agent);
  };
  const openDetails = (agent: ConsoleAgent) => {
    if (navigation?.openAgent) navigation.openAgent(agentKey(agent), "details");
    else onDetails(agent);
  };
  const clearFilters = () => {
    setQuery("");
    setGroup("");
    setFiltersOpen(false);
    setMembership("all");
    setParent("");
    setStateFilter(null);
  };
  const toggleState = (next: StateFilter) => {
    if (membership === "retired") setMembership("all");
    setStateFilter((current) => (current === next ? null : next));
  };
  const changeMembership = (next: Membership) => {
    if (next === "retired") setStateFilter(null);
    if (next !== "helpers") setParent("");
    setMembership(next);
  };

  // A live roster can lose its last helper or even an entire group while
  // filters are applied. Keep those controls available to lift the filter.
  const showTypes = helpers > 0 || retiredCount > 0 || membership !== "all";
  const byType: Record<Membership, number> = { all: directory.length, "long-lived": longLived, helpers, retired: retiredCount };
  const types = (Object.keys(byType) as Membership[]).filter(id => byType[id] || membership === id).map(id => ({
    id, label: TYPE_NAMES[id], count: byType[id], testId: `roster-type:${id}`,
  }));
  const parentName = React.useCallback((key: string) => {
    const agent = key ? findPeer(key) : undefined;
    return agent ? agentDisplayTitle(agent) : key;
  }, [findPeer]);
  const parentChoices = React.useCallback(() => {
    const counts = new Map<string, number>();
    for (const entry of directory) {
      if (!entry.retired && entry.parent) counts.set(entry.parent, (counts.get(entry.parent) || 0) + 1);
    }
    return Array.from(counts, ([key, count]) => {
      const label = parentName(key);
      const detail = label === key ? undefined : key;
      return { key, label, detail, count, search: `${label} ${key} ${findPeer(key)?.member_id || ""}`.toLowerCase() };
    }).sort((a, b) => compareDisplayNames(a.label, b.label));
  }, [directory, findPeer, parentName]);

  const groups: SegmentOption<Bucket>[] = [
    { id: "", label: "All", ariaLabel: "All", count: directory.length, testId: "roster-group:all" },
    ...buckets.map(({ bucket, count }) => ({ id: bucket, label: bucket, ariaLabel: bucket, count, testId: `roster-group:${bucket.toLowerCase()}` })),
  ];
  const showGroups = buckets.length > 1 || group !== "";
  const groupPicker = helpers > 0 || (showTypes && groups.length > 4)
    || (group && !buckets.some(({ bucket }) => bucket === group))
    || groups.length > 8 || buckets.some(({ bucket }) => bucket.length > 24)
    || (width > 0 && width < 660 && groups.length > 4);
  const groupChoices = React.useCallback(() => buckets.map(({ bucket, count }) => ({
    key: bucket, label: bucket, count,
  })), [buckets]);
  const filterCount = [group, stateFilter, membership !== "all", parent].filter(Boolean).length;
  const filtered = Boolean(query.trim() || filterCount);
  const stateChips: FilterChipProps[] = stateFilter
    ? [{
        label: STATE_FILTER_WORDS[stateFilter].label,
        tone: STATE_FILTER_WORDS[stateFilter].tone,
        pressed: true,
        onToggle: () => setStateFilter(null),
        testId: `roster-filter:${stateFilter}`,
      }]
    : [];

  const summary: Array<SummaryFact | null> = [
    filtered ? { key: "matches", text: plural(rows.length, "match", "matches"), testId: "roster-summary:matches" } : null,
    { key: "agents", text: plural(members, "agent") + (retiredCount ? " on team" : ""), testId: "roster-summary:agents" },
    working ? { key: "working", text: `${working} working`, tone: "live", testId: "roster-summary:working" } : null,
    problems
      ? { key: "attention", text: `${problems} need${problems === 1 ? "s" : ""} attention`, tone: critical ? "crit" : "warn", testId: "roster-summary:attention" }
      : null,
    retiredCount ? { key: "retired", text: `${retiredCount} retired`, testId: "roster-summary:retired" } : null,
  ];

  const menuItems = standardPanelMenu({
    density,
    onDensityChange: setDensity,
    showTechnicalIds: showIds,
    onShowTechnicalIdsChange: setShowIds,
    getCopyData: () => {
      const window = { sinceMs: localDayStart(nowMs), untilMs: nowMs };
      return directory.map(({ agent, name, key, index }) => {
        const { health, working } = states[index];
        return {
          identity: agent.identity,
          member_id: agent.member_id,
          name,
          status: rosterStatus(health, agent, working).word,
          health: health.kind,
          working,
          today: key ? ledger.totals(key, window) : agentActivity(null, agent, nowMs).today,
        };
      });
    },
    testIdPrefix: "roster",
  });

  const empty = rows.length === 0 ? (
    directory.length === 0 ? (
      <EmptyState
        illustration="agents"
        title="No agents yet"
        body="Agents appear here once a team is running. Start a team, or check that this console can see it."
      />
    ) : (
      <EmptyState
        kind="filtered"
        title={query.trim() ? `No agents match "${query.trim()}"` : "No agents match these filters"}
        body={joinMeta(
          membership !== "all" ? TYPE_NAMES[membership] : "", parentName(parent),
          group, stateFilter ? STATE_FILTER_WORDS[stateFilter].label : "",
        ) || undefined}
        action={<Button size="sm" onClick={clearFilters}>Clear filters</Button>}
      />
    )
  ) : null;

  const cardFor = (entry: RosterMember) => (
    <RosterCard
      key={entry.agent.member_id}
      entry={detailsFor(entry)}
      findPeer={findPeer}
      selected={detailOpen && active?.agent.member_id === entry.agent.member_id}
      onSelect={() => select(entry.agent)}
      onChat={actionVisibility?.chat !== false ? () => onChat(entry.agent) : undefined}
      chatLabel={actionLabels?.chat || "Open chat"}
      onDetails={actionVisibility?.inspect !== false ? () => openDetails(entry.agent) : undefined}
      detailsLabel={actionLabels?.inspect || "Details"}
      showIds={showIds}
    />
  );

  const rowFor = (entry: RosterMember) => {
    const { agent } = entry;
    const { health, working } = states[entry.index];
    const status = rosterStatus(health, agent, working);
    const activity = agentActivity(ledger, agent, nowMs);
    const identity = agent.identity || agent.member_id;
    return (
      <EntityRow
        key={agent.member_id}
        kind="agent"
        testId={`roster-row:${agent.member_id}`}
        className={entry.retired ? "roster__row is-retired" : "roster__row"}
        dataAttributes={{ "data-state": stateWord(agent) || "unknown", "data-health": agent.progress?.health || undefined, "data-status": health.kind }}
        mark={<AgentAvatar name={entry.name} size={22} live={working} />}
        title={<span title={identity}><NumberedName>{entry.name}</NumberedName></span>}
        activateLabel={entry.name}
        subtitle={joinMeta(roleWords(agent), rosterActivity(agent)) || undefined}
        trend={{
          values: activity.hourly,
          label: seriesWords(activity.hourly, activity.endMs, "event"),
          live: working,
          kind: "bars",
        }}
        figures={showIds ? [
          <TechnicalId className="roster__id" key="id" value={identity}
            tail={identity.includes("/") ? Math.min(14, identity.length - identity.lastIndexOf("/")) : undefined}
            copyLabel={`Copy identity of ${entry.name}`} />,
        ] : undefined}
        status={<StatusPill tone={status.tone} variant="quiet">{status.word}</StatusPill>}
        time={activity.lastActivityMs ? <RelativeTime value={activity.lastActivityMs} /> : undefined}
        selected={detailOpen && active?.agent.member_id === agent.member_id}
        live={working}
        onActivate={() => select(agent)}
      />
    );
  };

  const agentDrawer = active && detailOpen ? (
    <RosterDrawer
      key={active.agent.member_id}
      entry={detailsFor(active)}
      findPeer={findPeer}
      nowMs={nowMs}
      canResetLifecycle={canResetLifecycle}
      actionLabels={actionLabels}
      actionVisibility={actionVisibility}
      onChat={onChat}
      onDetails={openDetails}
      onLifecycle={onLifecycle}
      onSelectPeer={select}
      onClose={() => setDetailOpen(false)}
      identityControls={identityChanges ? agentIdentityControls(identityChanges.flags, active.agent.affordances) : undefined}
      onIdentityChange={(change, controls) =>
        setAgentChange({ name: active.agent.identity || active.agent.member_id, displayName: active.name, change, controls })}
    />
  ) : null;
  // A change of an agent and New agent each take the drawer: the change's
  // own drawer stays when the change takes the agent out of the roster, so
  // its outcome is read where it was asked for.
  const changeDrawer = identityChanges && agentChange ? (
    <DetailDrawer
      key={`${agentChange.name}:change`}
      testId={`roster-change:${agentChange.name}`}
      className="roster__drawer"
      title={<span title={agentChange.name}>{agentChange.displayName}</span>}
      ariaLabel={`${AGENT_CHANGE_WORDS[agentChange.change]} ${agentChange.displayName}`}
      mark={<AgentAvatar name={agentChange.displayName} size={36} />}
      subtitle={AGENT_CHANGE_WORDS[agentChange.change]}
      onClose={() => setAgentChange(null)}
      closeTestId="roster-change-close"
      // A confirmation is a dialog of its own and takes focus on its safe
      // choice; a form leaves it on the drawer's heading.
      autoFocus={agentChange.change === "edit"}
    >
      <AgentChangePanel
        api={identityChanges}
        change={agentChange.change}
        name={agentChange.name}
        displayName={agentChange.displayName}
        controls={agentChange.controls}
        waiting={agentChange.waiting}
        archived={agentChange.archived}
        onDetails={actionVisibility?.inspect !== false && active && (active.agent.identity || active.agent.member_id) === agentChange.name
          ? () => openDetails(active.agent)
          : undefined}
        onClose={() => setAgentChange(null)}
        onSwitch={(change) => setAgentChange({ ...agentChange, change })}
      />
    </DetailDrawer>
  ) : null;
  const createDrawer = identityChanges && form === "create" ? (
    <DetailDrawer
      testId="roster-new-agent-drawer"
      className="roster__drawer"
      title="New agent"
      subtitle="A long-term agent of this team"
      onClose={() => setForm(null)}
      closeTestId="roster-new-agent-close"
    >
      <NewAgentForm api={identityChanges} onClose={() => setForm(null)} />
    </DetailDrawer>
  ) : null;
  const teamDrawer = identityChanges?.team && form === "team" ? (
    <DetailDrawer
      testId="roster-team-drawer"
      className="roster__drawer"
      title="Team settings"
      subtitle="Review each agent before applying changes"
      onClose={() => setForm(null)}
      closeTestId="roster-team-close"
    >
      <TeamInstructions api={identityChanges} agents={agents} onClose={() => setForm(null)} />
    </DetailDrawer>
  ) : null;
  const drawer = changeDrawer ?? createDrawer ?? teamDrawer ?? (detailOpen ? agentDrawer : null);
  const closeDrawer = () => {
    if (changeDrawer) setAgentChange(null);
    else if (createDrawer || teamDrawer) setForm(null);
    else setDetailOpen(false);
  };

  // The panel measures itself before paint. In auto mode, avoid building
  // the list and its virtual window just to replace them with cards.
  // Server rendering and hydration still need the original list fallback.
  const client = React.useSyncExternalStore(subscribeNothing, () => true, () => false);
  const waitingForWidth = client && viewChoice === "auto" && !measured;
  const main = empty ?? (waitingForWidth ? null :
    <RosterWindow
      buckets={buckets}
      rows={rows}
      cards={view === "cards"}
      filterKey={JSON.stringify([query.trim(), group, stateFilter, membership, parent])}
      display={`${density}/${showIds}`}
      selected={detailOpen ? active?.agent.member_id ?? null : null}
      drawer={Boolean(drawer)}
      render={view === "cards" ? cardFor : rowFor}
    />
  );
  return (
    <PanelShell className="roster" testId="roster-panel" density={density} showTechnicalIds={showIds}>
      <div ref={measureRef} className="roster__measure" aria-hidden="true" />
      <PanelHeader
        title="Roster"
        summary={summary}
        summaryTestId="roster-summary"
        actions={teamOffered || identityChanges?.flags.canCreate ? (
          <>
            {teamOffered ? (
              <Button size="sm" aria-expanded={form === "team"}
                onClick={() => { setAgentChange(null); setForm("team"); }}
                data-testid="roster-team-instructions">
                Team settings
              </Button>
            ) : null}
            {identityChanges?.flags.canCreate ? (
              <Button variant="primary" size="sm" aria-expanded={form === "create"}
                onClick={() => { setAgentChange(null); setForm("create"); }}
                data-testid="roster-new-agent">
                New agent
              </Button>
            ) : null}
          </>
        ) : undefined}
        view={{
          ariaLabel: "Roster view",
          value: view,
          onChange: (next: RosterView) => setViewChoice(next),
          testId: "roster-view",
          options: [
            { id: "cards", label: "Cards", glyph: "clusters", testId: "roster-view:cards" },
            { id: "list", label: "List", glyph: "list", testId: "roster-view:list" },
          ],
        }}
        menu={{ label: "More actions for Roster", items: menuItems, triggerTestId: "roster-menu" }}
      />
      {directory.length ? (
        <GlanceStrip ariaLabel="Roster at a glance" testId="roster-glance">
          <FigureTile
            hero
            label="Agents"
            value={members}
            meter={({ width: room }) => {
              // The helpers are at the end of the bar. Draw the full
              // population in the space left by the actual figure.
              const meterWidth = Math.min(132, room);
              return (
                <BarcodeMeter
                  filled={longLived}
                  outlined={helpers}
                  live={workingLongLived}
                  liveOutlined={working - workingLongLived}
                  width={meterWidth}
                  segments={meterWidth / 4}
                  label={`${plural(members, "agent")}: ${longLived} long-lived, ${plural(helpers, "helper")}, ${working} working now`}
                />
              );
            }}
            foot={<BarcodeLegend filled={longLived} outlined={helpers} live={working} labels={{ live: "working" }} />}
            testId="roster-glance:agents"
          />
          <FigureTile
            label="Working"
            value={working}
            of={members}
            live={working > 0}
            foot={`${countWords(teamTurnsToday, "turn")} today`}
            title={`Show only the agents working now. ${seriesWords(teamTurns, teamEnd, "turn")}.`}
            onActivate={() => toggleState("working")}
            pressed={stateFilter === "working"}
            testId="roster-glance:working"
          />
          <FigureTile
            label="Idle"
            value={idle}
            onActivate={() => toggleState("idle")}
            pressed={stateFilter === "idle"}
            title="Show only idle agents"
            testId="roster-glance:idle"
          />
          <FigureTile
            label="Need attention"
            value={problems}
            tone={critical ? "crit" : warning ? "warn" : undefined}
            foot={
              problems ? (
                <span className="roster__attention-foot">
                  {degradedCount ? <span><StatusMark tone="warn" /> {degradedCount} degraded</span> : null}
                  {repairCount ? <span><StatusMark tone="warn" /> {repairCount} need{repairCount === 1 ? "s" : ""} repair</span> : null}
                  {stalledCount ? <span><StatusMark tone="crit" /> {stalledCount} stalled</span> : null}
                  {brokenCount ? <span><StatusMark tone="crit" /> {brokenCount} broken</span> : null}
                </span>
              ) : "All healthy"
            }
            onActivate={() => toggleState("attention")}
            pressed={stateFilter === "attention"}
            title="Show only the agents that need attention"
            testId="roster-glance:attention"
          />
        </GlanceStrip>
      ) : null}
      {directory.length ? (
        <FilterBar
          ariaLabel="Roster filters"
          className={cx("roster__filters", filtersOpen && "is-expanded")}
          afterSearch={showTypes || showGroups || stateFilter ? (
            <div className="roster__refine">
              {filtered && <span role="status">{plural(rows.length, "match", "matches")}</span>}
              <Button size="sm" className={filterCount ? "is-active" : undefined} aria-expanded={filtersOpen}
                data-testid="roster-refine" onClick={() => setFiltersOpen(open => !open)}>
                <KitGlyph name="filter" />
                Filters
                {filterCount > 0 && <span className="cc-count">{filterCount}</span>}
              </Button>
            </div>
          ) : undefined}
          search={{ label: "Search agents", value: query, onChange: setQuery, placeholder: "Search agents", testId: "roster-search" }}
          chips={stateChips}
          modified={filtered}
          onClear={clearFilters}
          testId="roster-filters"
        >
          {showTypes && (width > 0 && width < 720 ? (
            <SelectField label="Agent type" testId="roster-type" variant="chip" showLabel={false}
              className={membership === "all" ? undefined : "is-pressed"}
              value={membership} onChange={(value) => changeMembership(value as Membership)}
              options={types.map(({ id, label, count }) => ({
                value: id, label: `${label} (${count})`,
              }))}
            />
          ) : (
            <SegmentedControl ariaLabel="Agent type" value={membership} onChange={changeMembership}
              options={types} className="roster__groups" />
          ))}
          {membership === "helpers" && (
            <SearchPicker
              noun="agent"
              label="Filter helpers by parent agent"
              caption={parent ? parentName(parent) : "Parent agent"}
              reset={{ key: "", label: "All parents", count: helpers }}
              choices={parentChoices}
              value={parent}
              onChange={setParent}
              className={cx("cc-filter-chip", "roster__group-picker", parent && "is-pressed")}
              testId="roster-parent-picker"
            />
          )}
          {showGroups && groupPicker ? (
            <SearchPicker
              noun="group"
              label="Filter agents by group"
              caption={group || "All groups"}
              reset={{ key: "", label: "All groups", count: directory.length }}
              choices={groupChoices}
              value={group}
              onChange={setGroup}
              className={cx("cc-filter-chip", "roster__group-picker", group && "is-pressed")}
              testId="roster-group-picker"
            />
          ) : showGroups ? (
            <SegmentedControl ariaLabel="Agent groups" value={group} onChange={setGroup} options={groups} className="roster__groups" />
          ) : null}
        </FilterBar>
      ) : null}
      <DrawerLayout
        className="roster__layout"
        main={
          <div className="roster__main" data-view={view}>
            {identityChanges ? <PendingIdentityRequests api={identityChanges} /> : null}
            {main}
            {identityChanges ? (
              <ArchivedAgents
                api={identityChanges}
                onOpen={(agent, change) => {
                  setForm(null);
                  setAgentChange({
                    name: agent.name, displayName: agentShownName(agent), change, controls: { archive: false },
                    waiting: waitsForItsHost(agent),
                    archived: agent.archived,
                  });
                }}
              />
            ) : null}
          </div>
        }
        drawer={drawer}
        open={Boolean(drawer)}
        onClose={closeDrawer}
        persistKey="roster"
        defaultWidth={360}
        backLabel="All agents"
        backTestId="roster-detail-back"
        testId="roster-layout"
      />
    </PanelShell>
  );
}

/** Show the other connections first when the header already names the
 * parent. Resolve at most three names even on a densely wired team. */
function PeerNames({ peers, findPeer, parent }: {
  peers: string[];
  findPeer: FindPeer;
  parent?: ConsoleAgent;
}) {
  const limit = 2;
  const candidates = peers.slice(0, limit + 1).map(key => ({ key, agent: findPeer(key) }));
  if (parent) candidates.sort((a, b) => Number(a.agent === parent) - Number(b.agent === parent));
  const shown = candidates.slice(0, limit);
  return (
    <span className="roster__relations" aria-label={`Connected to ${plural(peers.length, "agent")}`}>
      <KitConnections />
      {shown.map(({ key, agent }) => (
        <AgentName key={key} id={agent?.identity || agent?.member_id || key} link
          className={cx("roster__relation", parent && agent === parent && "is-parent")} />
      ))}
      {peers.length > shown.length ? (
        <span className="roster__relation-more" title="Open the card for all connections">+{peers.length - shown.length}</span>
      ) : null}
    </span>
  );
}

function KitConnections() {
  return <KitGlyph name="link" className="roster__relations-mark" />;
}

function RosterCard({
  entry,
  findPeer,
  selected,
  onSelect,
  onChat,
  chatLabel,
  onDetails,
  detailsLabel,
  showIds,
}: {
  entry: RosterDetails;
  findPeer: FindPeer;
  selected: boolean;
  onSelect: () => void;
  onChat?: () => void;
  chatLabel: string;
  onDetails?: () => void;
  detailsLabel: string;
  showIds: boolean;
}) {
  const { agent, activity } = entry;
  const identity = agent.identity || agent.member_id;
  const turns = activity.today.turnsStarted;
  const sideChatOf = agent.side_chat_of || agent.labels?.side_chat_of;
  const role = roleAndGroup(agent, entry.bucket);
  const parent = entry.parent ? findPeer(entry.parent) : undefined;
  const relation = sideChatOf ? "Side chat" : "Helper";
  const parentName = parent && agentDisplayTitle(parent);
  return (
    <EntityCard
      kind="agent"
      testId={`roster-card:${agent.member_id}`}
      className={entry.retired ? "roster__card is-retired" : "roster__card"}
      dataAttributes={{ "data-state": stateWord(agent) || "unknown", "data-health": agent.progress?.health || undefined, "data-status": entry.health.kind }}
      mark={<AgentAvatar name={entry.name} size={28} live={entry.working} />}
      title={<span title={identity}><NumberedName>{entry.name}</NumberedName></span>}
      activateLabel={entry.name}
      subtitle={entry.parent ? (
        <span className="roster__parent" title={joinMeta(role, parentName ? `${relation} ${sideChatOf ? "of" : "for"} ${parentName}` : relation)}>
          <KitGlyph name={sideChatOf ? "chat" : "tree"} />
          {parentName ? (
            <>
              <span className="cc-visually-hidden">{sideChatOf ? "Side chat of " : "Helper for "}</span>
              <span className="roster__parent-name"><NumberedName>{parentName}</NumberedName></span>
            </>
          ) : relation}
        </span>
      ) : role || undefined}
      status={<StatusPill tone={entry.status.tone}>{entry.status.word}</StatusPill>}
      now={{ text: entry.now.text, live: entry.now.live }}
      trend={{
        values: activity.hourly,
        label: seriesWords(activity.hourly, activity.endMs, "event"),
        live: entry.working,
        kind: "bars",
      }}
      figures={[countWords(turns, "turn") + " today"]}
      // The live line already says since when; no second time on the card.
      relations={entry.peers.length ? <PeerNames peers={entry.peers} findPeer={findPeer} parent={parent} /> : undefined}
      technical={showIds ? [{ label: "Identity", value: identity }] : undefined}
      actions={
        onChat || onDetails ? (
          <>
            {onChat ? <IconButton glyph="chat" size="sm" label={`${chatLabel}: ${entry.name}`} onClick={onChat} data-testid={`roster-card-chat:${agent.member_id}`} /> : null}
            {onDetails ? <IconButton glyph="open" size="sm" label={`${detailsLabel}: ${entry.name}`} onClick={onDetails} data-testid={`roster-card-details:${agent.member_id}`} /> : null}
          </>
        ) : undefined
      }
      selected={selected}
      live={entry.working}
      onActivate={onSelect}
    />
  );
}

const HEAT_ROWS: Array<{ key: string; label: string; metric: "turnsStarted" | "toolCalls" | "messagesSent" | "failures" }> = [
  { key: "turns", label: "Turns", metric: "turnsStarted" },
  { key: "tools", label: "Tools", metric: "toolCalls" },
  { key: "messages", label: "Messages", metric: "messagesSent" },
  { key: "failures", label: "Failures", metric: "failures" },
];

function RosterDrawer({
  entry,
  findPeer,
  nowMs,
  canResetLifecycle,
  actionLabels,
  actionVisibility,
  onChat,
  onDetails,
  onLifecycle,
  onSelectPeer,
  onClose,
  identityControls,
  onIdentityChange,
}: {
  entry: RosterDetails;
  findPeer: FindPeer;
  nowMs: number;
  canResetLifecycle: boolean;
  actionLabels: RosterPanelProps["actionLabels"];
  actionVisibility: RosterPanelProps["actionVisibility"];
  onChat: (agent: ConsoleAgent) => void;
  onDetails: (agent: ConsoleAgent) => void;
  onLifecycle: RosterPanelProps["onLifecycle"];
  onSelectPeer: (agent: ConsoleAgent) => void;
  onClose: () => void;
  /** The changes of this agent's record the gateway offers this viewer. */
  identityControls?: AgentIdentityControls;
  onIdentityChange: (change: OpenAgentChange, controls: AgentIdentityControls) => void;
}) {
  const ledger = useActivityLedger();
  const { agent, activity } = entry;
  const identity = agent.identity || agent.member_id;
  const [confirming, setConfirming] = React.useState<ConfirmedLifecycleAction | null>(null);
  const change = lastChange(agent);
  const inFlight = agent.progress?.in_flight_work ?? 0;
  const showRespawn = actionVisibility?.respawn !== false && agent.affordances?.can_respawn && restartOffered(agent);
  const showReset = actionVisibility?.reset !== false && canResetLifecycle && resetOffered(agent);
  const showRetire = actionVisibility?.retire !== false && agent.affordances?.can_retire;
  const sideChatOf = agent.side_chat_of || agent.labels?.side_chat_of;
  const spawnedBy = entry.spawnedBy;
  const heatRows = React.useMemo(
    () => HEAT_ROWS.map((row) => ({
      key: row.key,
      label: row.label,
      values: ledger.series(entry.key, row.metric, { bins: 24, binMs: HOUR_MS, endMs: activity.endMs }),
    })),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [ledger.version, entry.key, activity.endMs],
  );
  const heatColumns = React.useMemo(
    () => Array.from({ length: 24 }, (_, index) => hourLabel(activity.endMs - (24 - index) * HOUR_MS)),
    [activity.endMs],
  );
  const busiest = heatRows[0].values.reduce((best, value, index, values) => (value > values[best] ? index : best), 0);
  const confirm = (action: ConfirmedLifecycleAction) => {
    setConfirming(null);
    onLifecycle(identity, action === "retire" ? "meta/retire" : "meta/reset");
  };
  return (
    <DetailDrawer
      testId={`roster-detail:${agent.member_id}`}
      className="roster__drawer"
      title={<span title={identity}>{entry.name}</span>}
      ariaLabel={`${entry.name}, details`}
      mark={<AgentAvatar name={entry.name} size={36} live={entry.working} />}
      status={<StatusPill tone={entry.status.tone}>{entry.status.word}</StatusPill>}
      subtitle={roleAndGroup(agent) || undefined}
      onClose={onClose}
      closeTestId="roster-detail-close"
      onOpenInPane={actionVisibility?.inspect !== false ? () => onDetails(agent) : undefined}
      openInPaneLabel={`Open ${entry.name}'s details beside`}
      technical={[
        { label: "Identity", value: agent.identity },
        agent.member_id !== agent.identity ? { label: "Member", value: agent.member_id } : null,
        { label: "Session", value: agent.session_id },
        typeof agent.generation === "number" ? { label: "Generation", value: agent.generation } : null,
        { label: "Kind", value: agent.kind, plain: true },
        { label: "Profile", value: agent.role, plain: true },
      ]}
    >
      <div className="roster__actions">
        <div className="cc-btn-row">
          {actionVisibility?.chat !== false ? (
            <Button variant="primary" onClick={() => onChat(agent)}>{actionLabels?.chat || "Open chat"}</Button>
          ) : null}
          {actionVisibility?.inspect !== false ? (
            <Button onClick={() => onDetails(agent)}>{actionLabels?.inspect || "Details"}</Button>
          ) : null}
        </div>
        {showRespawn || showReset || showRetire ? (
          <div className="cc-btn-row" role="group" aria-label="Lifecycle">
            {showRespawn ? (
              <Button size="sm" onClick={() => onLifecycle(identity, "meta/respawn")}>{actionLabels?.respawn || "Respawn"}</Button>
            ) : null}
            {showReset ? (
              <Button
                size="sm"
                aria-expanded={confirming === "reset"}
                data-testid={`roster-action:${agent.member_id}:reset`}
                onClick={() => setConfirming("reset")}
              >
                {actionLabels?.reset || "Reset"}
              </Button>
            ) : null}
            {showRetire ? (
              <Button
                size="sm"
                variant="danger"
                aria-expanded={confirming === "retire"}
                data-testid={`roster-action:${agent.member_id}:retire`}
                onClick={() => setConfirming("retire")}
              >
                {actionLabels?.retire || "Retire"}
              </Button>
            ) : null}
          </div>
        ) : null}
        {identityControls ? (
          <AgentChangeButtons
            controls={identityControls}
            open={null}
            onOpen={(change) => onIdentityChange(change, identityControls)}
            testIdPrefix={`roster-action:${agent.member_id}`}
          />
        ) : null}
        {confirming ? (
          <LifecycleConfirm
            action={confirming}
            name={entry.name}
            actionLabel={confirming === "retire" ? actionLabels?.retire : actionLabels?.reset}
            onConfirm={() => confirm(confirming)}
            onCancel={() => setConfirming(null)}
            testId={`roster-${confirming}-confirm:${agent.member_id}`}
            confirmTestId={`roster-${confirming}-confirm-yes:${agent.member_id}`}
            cancelTestId={`roster-${confirming}-confirm-cancel:${agent.member_id}`}
          />
        ) : null}
      </div>
      <DrawerSection label="Now" testId="roster-detail-now">
        <p className="roster__now" data-live={entry.now.live ? "true" : undefined}>
          {entry.now.live ? <StatusMark tone="live" /> : null}
          {entry.now.text}
        </p>
        <KeyValueList
          items={[
            // The status is the header's pill and the line above; no Status row.
            agent.progress ? { label: "In flight", value: inFlight === 0 ? "Nothing" : plural(inFlight, "task") } : null,
            change.words
              ? {
                  label: "Last change",
                  value: (
                    <>
                      {change.words}
                      {change.at ? <>{", "}<RelativeTime value={change.at} /></> : null}
                    </>
                  ),
                }
              : null,
            agent.addressable === false ? { label: "Reachability", value: "Internal only" } : null,
            sideChatOf ? { label: "Side chat of", value: <AgentName id={sideChatOf} link /> } : null,
            spawnedBy ? { label: "Started by", value: <AgentName id={spawnedBy} link /> } : null,
          ]}
        />
      </DrawerSection>
      <DrawerSection
        label="Activity · 24h"
        action={`${countWords(activity.today.turnsStarted, "turn")} today`}
        testId="roster-detail-activity"
      >
        <ActivityBars
          values={activity.hourly}
          end={activity.endMs}
          width="auto"
          height={48}
          live={entry.working}
          unit="events"
          label={seriesWords(activity.hourly, activity.endMs, "event")}
        />
      </DrawerSection>
      <DrawerSection label="By hour" action={heatRows[0].values[busiest] ? `busiest ${hourLabel(activity.endMs - (24 - busiest) * HOUR_MS)}` : undefined} testId="roster-detail-heat">
        <HeatStrip
          rows={heatRows}
          columns={heatColumns}
          cell={9}
          gap={2}
          rowLabelWidth={56}
          columnTick={(index) => (index % 6 === 0 ? heatColumns[index].slice(0, 2) : null)}
          label={`${entry.name}'s activity per hour over the last 24 hours: ${heatRows.map((row) => `${row.values.reduce((a, b) => a + b, 0)} ${row.label.toLowerCase()}`).join(", ")}`}
          formatCell={(row, column, value) => `${row.label} · ${heatColumns[column]} · ${value}`}
          testId="roster-detail-heat-strip"
        />
      </DrawerSection>
      {entry.peers.length ? (
        <DrawerSection label="Connected to" count={entry.peers.length} testId="roster-detail-peers">
          <AgentConnections peers={entry.peers} findPeer={findPeer} onSelect={onSelectPeer} />
        </DrawerSection>
      ) : null}
    </DetailDrawer>
  );
}
