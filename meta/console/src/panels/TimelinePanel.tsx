import React from "react";
import { PageControls } from "../../../packages/console-components/src/panel-kit/page-controls";
import { SearchPicker } from "../../../packages/console-components/src/panel-kit/search-picker";
import { classifyFrame } from "../lib/frame-classifier";
import { agentHealth, isAgentWorking } from "../lib/agent-status";
import { useActivityLedger } from "../lib/activity-ledger";
import type { ConsoleAgent, ConsoleFrame } from "../types";
import {
  AgentAvatar,
  AgentName,
  Button,
  DetailDrawer,
  DrawerLayout,
  DrawerSection,
  EmptyState,
  FigureTile,
  FilterBar,
  GlanceStrip,
  IconButton,
  KitGlyph,
  LoadingState,
  Notice,
  PanelBody,
  PanelHeader,
  PanelShell,
  RelativeTime,
  SelectField,
  StatusMark,
  StatusPill,
  agentDisplayName,
  cx,
  formatAbsoluteTime,
  formatClockTime,
  formatDuration,
  plural,
  standardPanelMenu,
  useAgentDirectory,
  useConsoleNavigation,
  usePanelDensity,
  useShowTechnicalIds,
  type Tone,
} from "../../../packages/console-components/src/panel-kit";
import { Swimlanes, type SwimlaneItem } from "../../../packages/console-components/src/viz/charts/swimlanes";
import {
  createActivityProjection,
  createEntrySearch,
  entrySentence,
  isProblem,
  type ActivityEntry,
} from "./activity/activity-model";
import {
  STORY_FILTERS,
  createLaneProjection,
  createActivityWindow,
  createStoryProjection,
  filterCounts,
  fitLaneTime,
  foldFacts,
  rowEntries,
  startOfLocalDay,
  todayBins,
  todayWindow,
  turnFacts,
  turnForSpan,
  turnOutcomeWords,
  type StoryFilter,
  type StoryFold,
  type StoryRow,
  type TodayView,
} from "./activity/story-model";
import { ActivityAgentPicker } from "./activity/agent-picker";
import { CoordinationTrends, type CoordinationInput } from "./CoordinationTrends";
import { historyFact, historyHint } from "./activity/history-coverage";
import { BACKFILL_AGENTS, useHistoryBackfill, type HistoryLoader } from "./activity/use-history-backfill";
import { VirtualRows } from "../../../packages/console-components/src/panel-kit/virtual-rows";
import type { PendingApprovalLike } from "./activity/signals-model";

interface TimelinePanelProps {
  /** Observations already scoped to a member of this roster. */
  coordination?: CoordinationInput;
  /** The console's live activity buffer, newest first. */
  frames: ConsoleFrame[];
  /** The agents' loaded history logs, in any order. */
  historyFrames?: readonly ConsoleFrame[];
  /** The roster: lane names, who is working now, and whose history to load. */
  agents?: readonly ConsoleAgent[];
  /** Approvals waiting for a decision. */
  approvals?: readonly PendingApprovalLike[];
  /** Loads one agent's history for the day (the console's identity log). */
  loadHistory?: HistoryLoader;
  /** A value that changes when the set of loaded mobs does: an agent not read while its mob was not loaded is asked again then. */
  loadedMobs?: string;
  /** Start in this pane directly from a quiet day's activity. */
  onBrowseAgents?: () => void;
  /** Fallbacks while the console provides no navigation context. */
  onOpenAgent?: (identity: string, how: "details" | "chat") => void;
  onOpenApproval?: (pendingId: string) => void;
}

/** Part of a sentence: plain words, or an agent shown by display name
 * (null for events without one, which read "System"). */
type Segment = string | { agent: string | null };

/** One event of the day in words: a sentence, an optional excerpt, a tone
 * for its mark and its family. Interaction IDs never appear. */
export interface TodayLine {
  segments: Segment[];
  snippet?: string;
  tone: Tone;
  kind: string;
}

/** The sentence for one frame, from the shared classifier. Agents are named
 * through the directory when rendered; frames without an agent read
 * "System". */
export function describeTodayFrame(frame: ConsoleFrame): TodayLine {
  const classified = classifyFrame(frame);
  return {
    segments: classified.segments,
    ...(classified.snippet ? { snippet: classified.snippet } : {}),
    tone: classified.tone,
    kind: classified.severity === "crit" ? "Problem" : classified.familyWord,
  };
}

const VIEW_OPTIONS: ReadonlyArray<{ id: TodayView; label: string; testId: string }> = [
  { id: "day", label: "Day", testId: "timeline-view:day" },
  { id: "3h", label: "3h", testId: "timeline-view:3h" },
  { id: "1h", label: "1h", testId: "timeline-view:1h" },
];
const ROW_ESTIMATE = { comfortable: 46, compact: 34 } as const;
const HOUR_ESTIMATE = 30;
const needsSingleFilter = (height: number) => height > 0 && height < 240;

type StoryItem =
  | { kind: "hour"; key: string; startMs: number; count: number }
  | { kind: "row"; key: string; row: StoryRow; depth: 0 | 1 };

type Selection = (
  | { kind: "coordination" }
  | { kind: "row"; key: string }
  | { kind: "span"; id: string; agent: string; interactionId?: string; runId?: string }
  | { kind: "entry"; key: string }
) & { group?: { items: readonly SwimlaneItem[]; index: number } };

function markerLabel(item: SwimlaneItem): string {
  if (item.kind === "span") return item.span.label;
  if (item.kind === "link") return item.link.label;
  return item.mark.label;
}

/** Multiple messages or turns can fall on a single mark at this zoom.
 * Keep a native menu for short lists. A burst across a whole colony
 * needs search and should only build its choices when opened. */
function NearbyMarks({ group: { items, index }, onSelect }: {
  group: NonNullable<Selection["group"]>;
  onSelect: (item: SwimlaneItem, group: readonly SwimlaneItem[]) => void;
}) {
  const kind = items[0].kind;
  const noun = kind === "span" ? "turn" : kind === "link" ? "message" : kind === "problem" ? "problem" : "event";
  const label = `Select ${noun} at this time`;
  const caption = `${noun[0].toUpperCase() + noun.slice(1)} ${(index + 1).toLocaleString()} of ${items.length.toLocaleString()}`;
  const move = (position: number) => onSelect(items[position], items);
  const choices = React.useCallback(() => items.map((item, i) => ({
    key: String(i + 1), label: `${i + 1}. ${markerLabel(item)}`,
  })), [items]);

  return (
    <div className="today__nearby">
      <PageControls index={index} total={items.length} label={noun} onChange={move}>
        {items.length > 24 ? (
          <SearchPicker
            noun={noun} label={`${label}, ${caption}`} caption={caption} choices={choices} value={String(index + 1)}
            onChange={key => move(Number(key) - 1)} searchIcon
            className="today__find-mark" testId="timeline-nearby-picker"
          />
        ) : (
          <label>
            {caption}
            <KitGlyph name="chevron" />
            <select aria-label={label} value={index} onChange={event => move(Number(event.target.value))}>
              {items.map((item, i) => <option key={item.id} value={i}>{i + 1}. {markerLabel(item)}</option>)}
            </select>
          </label>
        )}
      </PageControls>
    </div>
  );
}

function severityMarkTone(row: StoryRow): Tone {
  if (row.severity === "crit") return "crit";
  if (row.severity === "warn") return "warn";
  if (row.kind === "event") {
    if (row.entry.family === "approval") return "warn";
    return row.entry.tone === "ok" ? "ok" : row.entry.tone === "info" ? "info" : "neutral";
  }
  if (row.kind === "turn") {
    const outcome = turnOutcomeWords(row);
    return outcome?.tone === "ok" ? "ok" : "neutral";
  }
  return "neutral";
}

function storyRowTestKey(row: StoryRow): string {
  return row.key;
}

function joinWords(parts: ReadonlyArray<string | null | undefined | false>): string {
  return parts.filter(Boolean).join(" · ");
}

/** The sentence with agents as names (links when the console can open them). */
function Sentence({ entry, link }: { entry: Pick<ActivityEntry, "segments">; link: boolean }) {
  return (
    <>
      {entry.segments.map((segment, index) =>
        typeof segment === "string" ? (
          <React.Fragment key={index}>{segment}</React.Fragment>
        ) : segment.agent === null ? (
          <span key={index} className="today__who">System</span>
        ) : (
          <AgentName key={index} id={segment.agent} link={link} className="today__who" />
        ),
      )}
    </>
  );
}

// Typing in the story, expanding a turn and paging through a drawer
// should leave the chart and its keyboard selection alone.
const ActivityChart = React.memo(Swimlanes);

export const TimelinePanel = React.memo(function TimelinePanel({
  coordination,
  frames,
  historyFrames,
  agents,
  approvals,
  loadHistory,
  loadedMobs,
  onBrowseAgents,
  onOpenAgent,
  onOpenApproval,
}: TimelinePanelProps): React.JSX.Element {
  const directory = useAgentDirectory();
  const navigation = useConsoleNavigation();
  const ledger = useActivityLedger({ tickMs: 30_000 });
  const [view, setView] = React.useState<TodayView>("day");
  const [filter, setFilter] = React.useState<StoryFilter>("all");
  const [query, setQuery] = React.useState("");
  const [density, setDensity] = usePanelDensity("timeline");
  const [showTechnicalIds, setShowTechnicalIds] = useShowTechnicalIds("timeline");
  const [selection, setSelection] = React.useState<Selection | null>(null);
  const [open, setOpen] = React.useState<Set<string>>(() => new Set());
  const storyRef = React.useRef<HTMLDivElement | null>(null);
  const scrollRef = React.useRef<HTMLElement | null>(null);
  const nameOf = React.useCallback((key: string) => agentDisplayName(key, directory) || key, [directory]);
  const canLink = Boolean(navigation?.openAgent);
  const nowMs = ledger.nowMs;

  // Load the day's history of the most active agents, four at a time.
  const [located, setLocated] = React.useState("");
  const history = useHistoryBackfill(agents, loadHistory, loadedMobs, located);
  const loading = history.loading;
  const loadedOnce = history.loaded;
  // Refresh rereads the recent agents. Loading an older batch in the
  // background should leave this action available.
  const refreshing = loading && !loadedOnce;

  const project = React.useMemo(() => createActivityProjection({ directory }), [directory]);
  const activity = React.useMemo(() => project(frames, historyFrames), [project, frames, historyFrames]);
  // A tick can make a deadline overdue. Keep every other clock update
  // from synthesizing a new copy of each outstanding approval.
  const expiredThrough = (approvals ?? []).reduce((last, approval) => {
    const at = approval.deadlineAtMs;
    return at !== undefined && at < nowMs ? Math.max(last, at) : last;
  }, -Infinity);
  const pending = React.useMemo(() =>
    (approvals ?? []).flatMap(approval => approvalEntry(approval, expiredThrough)).sort((a, b) => b.atMs - a.atMs),
  [approvals, expiredThrough]);
  const allEntries = React.useMemo(() => {
    if (!pending.length) return activity;
    // Both lists are newest first. As before, approvals win timestamp ties.
    const merged: ActivityEntry[] = [];
    let i = 0;
    for (const entry of activity) {
      while (i < pending.length && pending[i].atMs >= entry.atMs) merged.push(pending[i++]);
      merged.push(entry);
    }
    while (i < pending.length) merged.push(pending[i++]);
    return merged;
  }, [activity, pending]);
  // The day ends now, or at its newest event when a clock runs ahead.
  const newestMs = view === "day" ? allEntries[0]?.atMs : undefined;
  const range = React.useMemo(() => {
    const base = todayWindow(view, nowMs);
    if (newestMs !== undefined && newestMs > base.end && startOfLocalDay(newestMs) === base.start) {
      return { start: base.start, end: newestMs };
    }
    return base;
  }, [view, nowMs, newestMs]);
  const selectWindow = React.useMemo(createActivityWindow, []);
  const entries = React.useMemo(() => selectWindow(allEntries, range), [selectWindow, allEntries, range]);
  const updatedAt = React.useRef<{ entries: ActivityEntry[]; at: number } | null>(null);
  if (updatedAt.current?.entries !== allEntries) updatedAt.current = { entries: allEntries, at: Date.now() };

  const runs = React.useMemo(() => ledger.runSpans(null, { sinceMs: range.start, untilMs: range.end }), [ledger, range]);
  const [bodyHeight, setBodyHeight] = React.useState(0);
  // A full chart (two event bands, three named lanes and the rest of the
  // team) and two lines of filters still need to leave a readable event.
  // An explicit choice, including locating an agent, survives resizes.
  const [chartChoice, setChartChoice] = React.useState<boolean | null>(null);
  const chartOpen = chartChoice ?? (!bodyHeight || bodyHeight >= 400);
  const short = needsSingleFilter(bodyHeight);
  const restoreFilter = React.useRef(false);
  const [fitTime, setFitTime] = React.useState(false);
  // A mark's drawer can remain open when the chart is folded. Keep its
  // neighbours available until that drawer closes.
  const summaryOnly = !chartOpen && selection?.kind !== "span" && !selection?.group;
  const tools = React.useMemo(() => summaryOnly ? [] : ledger.toolSpans(null, { sinceMs: range.start, untilMs: range.end }),
    [ledger, range, summaryOnly]);
  const agentsByKey = React.useMemo(() => {
    const map = new Map<string, ConsoleAgent>();
    for (const agent of agents ?? []) {
      for (const key of [agent.identity, agent.member_id]) if (key) map.set(key, agent);
    }
    return map;
  }, [agents]);
  const isLive = React.useCallback((identity: string) => {
    const known = directory.lookup(identity);
    const agent = agentsByKey.get(identity) ?? (known ? agentsByKey.get(known.id) : undefined);
    const openRun = ledger.hasOpenRun(identity);
    return agent ? isAgentWorking(agent, { openRun }) : openRun;
  }, [agentsByKey, directory, ledger]);
  const [lanePage, setLanePage] = React.useState(0);
  const chartId = React.useId();
  const reposition = React.useRef(true);
  const laneHeight = density === "compact" ? 22 : bodyHeight && bodyHeight < 520 ? 24 : 28;
  // Leave room for the filters and a story row even on a short screen.
  // Reserve one more lane for agents on the other pages.
  const rowSpace = Math.min(bodyHeight * 0.43, bodyHeight - 300);
  const laneLimit = bodyHeight ? Math.max(3, Math.min(12, Math.floor(rowSpace / laneHeight) - 1)) : 12;
  React.useLayoutEffect(() => {
    // When the chips and the native selector trade places, continue at the
    // currently applied filter unless the user has already moved elsewhere.
    if (!restoreFilter.current) return;
    restoreFilter.current = false;
    const main = storyRef.current?.parentElement;
    if (!main || main.ownerDocument.activeElement !== main.ownerDocument.body) return;
    main.querySelector<HTMLElement>('.today__filters :is(select, .cc-filter-chip[aria-pressed="true"])')
      ?.focus({ preventScroll: true });
  }, [short]);

  const workingAgents = React.useMemo(() => (agents ?? []).flatMap(agent => {
    const id = agent.identity || agent.member_id;
    return id && isAgentWorking(agent) ? [id] : [];
  }), [agents]);
  const projectLanes = React.useMemo(createLaneProjection, []);
  const lanes = React.useMemo(
    () => projectLanes({ entries, runs, tools, summaryOnly, window: range, nameOf, isLive, workingAgents,
      pinned: located ? [located] : undefined, maxLanes: laneLimit, page: lanePage }),
    [projectLanes, entries, runs, tools, summaryOnly, range, nameOf, isLive, workingAgents, located, laneLimit, lanePage],
  );
  const extent = React.useMemo(() => chartOpen ? fitLaneTime(lanes, range) : null, [chartOpen, lanes, range]);
  // Only offer the zoom when at least half the chart would be empty.
  // Keep the reset available as new events arrive and extend the axis.
  const offerFit = chartOpen && (fitTime || (extent && extent.end - extent.start <= (range.end - range.start) / 2));
  const axis = fitTime && extent ? extent : range;
  const axisLabel = fitTime ? `${formatClockTime(axis.start)}–${formatClockTime(axis.end)}` : "";
  const firstLane = lanes.page * laneLimit + 1;
  const lastLane = firstLane + lanes.ranked.length - lanes.quieter.length - 1;
  const showPager = lanes.pages > 1;
  const showPicker = showPager || Boolean(located) || (agents?.length ?? 0) > BACKFILL_AGENTS;
  const movePage = React.useCallback((page: number) => {
    setLanePage(page);
    setChartChoice(true);
  }, []);

  // Glance figures: the ledger counts turns, tools and messages (once per
  // message); the entries count problems.
  const totals = React.useMemo(() => ledger.totals(null, { sinceMs: range.start, untilMs: range.end }), [ledger, range]);
  const bins = todayBins(view, range);
  const turnTrend = React.useMemo(
    () => ledger.series(null, "turnsStarted", { bins: Math.min(bins.bins, 48), binMs: bins.binMs, endMs: range.end }),
    [ledger, bins.bins, bins.binMs, range.end],
  );
  const traffic = React.useMemo(() => ledger.traffic({ sinceMs: range.start, untilMs: range.end }), [ledger, range]);
  const messageCount = traffic.reduce((sum, pair) => sum + pair.count, 0);
  const activeAgents = lanes.active;
  const workingNow = lanes.working;
  const { crit, warn, failedTurns, toolProblems, counts } = React.useMemo(() => {
    let crit = 0;
    let warn = 0;
    let failedTurns = 0;
    let toolProblems = 0;
    for (const entry of entries) {
      if (entry.severity === "crit") {
        crit++;
        if (entry.family === "turn") failedTurns++;
      } else if (entry.severity === "warn") warn++;
      if ((entry.family === "tool" || entry.family === "workgraph") && isProblem(entry)) toolProblems++;
    }
    return { crit, warn, failedTurns, toolProblems, counts: filterCounts(entries) };
  }, [entries]);

  const search = React.useMemo(() => createEntrySearch(nameOf), [nameOf]);
  const projectStory = React.useMemo(createStoryProjection, []);
  const story = React.useMemo(() => projectStory(entries, { filter, query, nameOf, search }), [projectStory, entries, filter, query, nameOf, search]);
  const items = React.useMemo<StoryItem[]>(() => {
    const list: StoryItem[] = [];
    for (const hour of story) {
      list.push({ kind: "hour", key: hour.key, startMs: hour.startMs, count: hour.count });
      for (const row of hour.rows) {
        list.push({ kind: "row", key: row.key, row, depth: 0 });
        if (row.kind === "fold" && open.has(row.key)) {
          for (const child of row.rows) list.push({ kind: "row", key: `${row.key}/${child.key}`, row: child, depth: 1 });
        }
      }
    }
    return list;
  }, [story, open]);

  React.useLayoutEffect(() => {
    scrollRef.current = storyRef.current?.closest<HTMLElement>(".cc-drawer-layout__main") ?? null;
  });
  const estimate = React.useCallback((item: StoryItem) =>
    item.kind === "hour" ? HOUR_ESTIMATE : ROW_ESTIMATE[density], [density]);
  const searching = filter !== "all" || Boolean(query);
  React.useLayoutEffect(() => {
    reposition.current = true;
  }, [searching, filter, view, density, chartOpen, laneLimit]);
  React.useLayoutEffect(() => {
    // When filtering a long story, bring the newest match just below
    // the sticky filters. Leave the chart visible if it was in view.
    const scroller = scrollRef.current;
    const list = storyRef.current;
    if (!scroller || !list || !reposition.current) return;
    // Keep an aligned viewport until it moves. Reading layout on every
    // character otherwise forces a synchronous reflow of the results.
    reposition.current = false;
    if (!scroller.scrollTop && !searching) return;
    const inset = list.previousElementSibling?.getBoundingClientRect().height ?? 0;
    const top = list.getBoundingClientRect().top - scroller.getBoundingClientRect().top;
    if (top < inset || (searching && top + HOUR_ESTIMATE + ROW_ESTIMATE[density] > scroller.clientHeight)) {
      scroller.scrollTop += top - inset;
    }
  }, [filter, query, view, density, searching]);

  const openChat = (identity: string) => {
    if (navigation?.openAgent) navigation.openAgent(identity, "chat");
    else onOpenAgent?.(identity, "chat");
  };
  const openDetails = React.useCallback((identity: string) => {
    if (navigation?.openAgent) navigation.openAgent(identity, "details");
    else onOpenAgent?.(identity, "details");
  }, [navigation, onOpenAgent]);
  const openApproval = (pendingId: string) => {
    if (navigation?.openApproval) navigation.openApproval(pendingId);
    else onOpenApproval?.(pendingId);
  };
  const canOpenAgent = Boolean(navigation?.openAgent || onOpenAgent);
  const canOpenApproval = Boolean(navigation?.openApproval || onOpenApproval);

  const onLaneSelect = React.useCallback((item: SwimlaneItem, groupItems?: readonly SwimlaneItem[]) => {
    const group = groupItems ? { items: groupItems, index: groupItems.indexOf(item) } : undefined;
    if (item.kind === "span") {
      const span = lanes.spans.find((candidate) => candidate.id === item.id);
      if (span) setSelection({ kind: "span", id: span.id, agent: span.agent, interactionId: span.interactionId, runId: span.runId, group });
      return;
    }
    const key = item.kind === "link"
      ? lanes.links.find((link) => link.id === item.id)?.entryKey
      : [...lanes.marks, ...lanes.problems].find((mark) => mark.id === item.id)?.entryKey;
    if (key) setSelection({ kind: "entry", key, group });
  }, [lanes]);

  const laneRows = React.useMemo(() => lanes.lanes.map((lane) => ({
    id: lane.id,
    label: lane.label,
    title: lane.agents ? `${lane.label} · ${lane.agents.slice(0, 5).map(nameOf).join(", ")}${lane.agents.length > 5 ? "…" : ""}` : lane.label,
    ...(lane.agents ? { onActivate: () => movePage((lanes.page + 1) % lanes.pages), activateLabel: "Show other agents" } : {}),
    live: lane.live,
    highlighted: lane.id === located,
    folded: Boolean(lane.agents),
    ...(lane.agent && canOpenAgent ? { onActivate: () => openDetails(lane.agent!), activateLabel: `Open ${lane.label}'s details` } : {}),
  })), [lanes, nameOf, located, canOpenAgent, movePage, openDetails]);

  const selectedRow = React.useMemo<StoryRow | undefined>(() => {
    if (!selection || selection.kind === "coordination") return undefined;
    if (selection.kind === "row") {
      for (const hour of story) {
        for (const row of hour.rows) {
          if (row.key === selection.key) return row;
          if (row.kind === "fold") {
            const child = row.rows.find(item => item.key === selection.key);
            if (child) return child;
          }
        }
      }
      return undefined;
    }
    if (selection.kind === "span") return turnForSpan(entries, selection);
    const entry = allEntries.find(item => item.key === selection.key);
    return entry ? { kind: "event", key: `event:${entry.key}`, entry, actor: entry.actor, atMs: entry.atMs, severity: entry.severity } : undefined;
  }, [selection, story, entries, allEntries]);
  const selectedSpan = selection?.kind === "span" ? lanes.spans.find((span) => span.id === selection.id) : undefined;
  // The lane mark of what the drawer shows: a span, or an event's mark.
  const selectedLaneId = (() => {
    if (!selection) return null;
    if (selection.kind === "span") return selection.id;
    const markOf = (key: string) => [...lanes.problems, ...lanes.marks, ...lanes.links].find((mark) => mark.entryKey === key)?.id ?? null;
    if (selection.kind === "entry") return markOf(selection.key);
    const row = selectedRow;
    if (row?.kind === "event") return markOf(row.entry.key);
    if (row?.kind === "turn") {
      return lanes.spans.find((span) => span.agent === row.actor && span.interactionId === row.interactionId)?.id ?? null;
    }
    return null;
  })();

  const comparing = selection?.kind === "coordination";
  const toggleCoordination = () => setSelection(comparing ? null : { kind: "coordination" });
  const menuItems = standardPanelMenu({
    viewOptions: coordination ? [{
      kind: "item", id: "coordination", label: comparing ? "Close coordination" : "Coordination",
      onSelect: toggleCoordination, testId: "timeline-menu:coordination",
    }] : [],
    density,
    onDensityChange: setDensity,
    showTechnicalIds,
    onShowTechnicalIdsChange: setShowTechnicalIds,
    getCopyData: () => entries.slice(0, 500).map((entry) => ({
      at: new Date(entry.atMs).toISOString(),
      family: entry.family,
      severity: entry.severity,
      sentence: entrySentence(entry, nameOf),
      snippet: entry.snippet ?? null,
      agent: entry.actor,
      target: entry.target ?? null,
      interaction_id: entry.interactionId ?? null,
    })),
    onRefresh: loadHistory ? history.refresh : undefined,
    refreshing,
    testIdPrefix: "timeline",
  });

  const windowWords = view === "day" ? "today" : view === "3h" ? "in the last 3 hours" : "in the last hour";
  const summary = [
    { key: "events", text: plural(entries.length, "event") + (view === "day" ? "" : view === "3h" ? " in 3h" : " in 1h") },
    historyFact(history.coverage, located, nameOf),
    { key: "agents", text: `${plural(activeAgents, "agent")} active` },
    workingNow ? { key: "working", text: `${workingNow} working now`, tone: "live" as const, announce: false } : null,
    failedTurns ? { key: "failed", text: plural(failedTurns, "failed turn"), tone: "crit" as const } : null,
  ];

  const oldestLoaded = allEntries.length ? allEntries[allEntries.length - 1].atMs : null;
  const locatedHint = located && historyHint(history.coverage?.states.get(located));
  const partial = Boolean(oldestLoaded && oldestLoaded > range.start + 5 * 60_000 && !loadHistory);
  const firstLoad = loading && !loadedOnce && entries.length === 0;
  const hasChart = lanes.lanes.length > 0 || firstLoad;
  const hasLanes = hasChart || showPicker;
  const storyInset = React.useRef<number | null>(null);
  // A large roster must leave space to reach the story and its filters.
  // The drawer's main scrollport is independent of the chart height.
  React.useLayoutEffect(() => {
    const story = storyRef.current;
    const target = story?.closest<HTMLElement>(".cc-drawer-layout__main");
    const filters = story?.previousElementSibling;
    if (!target || !story || !filters || typeof ResizeObserver === "undefined") return;
    const moved = () => { reposition.current = true; };
    target.addEventListener("scroll", moved, { passive: true });
    const observer = new ResizeObserver(() => {
      const height = target.clientHeight;
      if (!height) return;
      moved();
      // VirtualRows covers changes inside the list. Keep the same reading
      // position when controls above it change height, too. Sticky controls
      // occupy the top of the viewport even after scrolling past the chart.
      const inset = getComputedStyle(filters).position === "sticky" ? filters.getBoundingClientRect().height : 0;
      const before = storyInset.current;
      const top = target.scrollTop;
      const after = Math.round(story.getBoundingClientRect().top - target.getBoundingClientRect().top + top - inset);
      storyInset.current = after;
      if (before !== null && before !== after && top > Math.max(before, after) + 1) target.scrollTop += after - before;
      const focus = target.ownerDocument.activeElement;
      if (focus?.matches(".today__filters :is(.cc-filter-chip, select)") && target.contains(focus)) {
        restoreFilter.current = focus.matches("select") !== needsSingleFilter(height);
      }
      setBodyHeight(height);
    });
    observer.observe(target);
    for (let control = story.previousElementSibling; control; control = control.previousElementSibling) {
      observer.observe(control);
    }
    return () => {
      observer.disconnect();
      target.removeEventListener("scroll", moved);
    };
  }, [hasLanes, partial]);

  const toggleOpen = (key: string) => setOpen((prev) => {
    const next = new Set(prev);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    return next;
  });

  const renderStoryRow = (item: Extract<StoryItem, { kind: "row" }>, measure: React.RefCallback<HTMLElement>) => {
    const { row, depth } = item;
    const selected = selection?.kind === "row" && selection.key === row.key;
    const markTone = severityMarkTone(row);
    const time = row.kind === "turn" ? row.startMs : row.atMs;
    let main: React.ReactNode;
    let meta: React.ReactNode = null;
    let actorKey: string | null = null;
    if (row.kind === "event") {
      const entry = row.entry;
      actorKey = entry.actor;
      main = (
        <>
          <Sentence entry={entry} link={canLink} />
          {entry.snippet ? <span className="today__snippet">{`: ${entry.snippet}`}</span> : null}
        </>
      );
      meta = joinWords([entry.family === "approval" && entry.frame.event === "approval_pending" ? "waiting for a decision" : null, entry.familyWord]);
    } else if (row.kind === "turn") {
      actorKey = row.actor;
      const lead = row.request ?? row.outcome ?? row.entries[0];
      const outcome = turnOutcomeWords(row);
      const working = !row.outcome && isLive(row.actor);
      main = (
        <>
          <Sentence entry={lead} link={canLink} />
          {lead.snippet ? <span className="today__snippet">{`: ${lead.snippet}`}</span> : null}
        </>
      );
      meta = (
        <>
          {working ? <span className="today__live"><StatusMark tone="live" />working now</span> : outcome ? (
            <span className="today__outcome" data-tone={outcome.tone}>{outcome.text}</span>
          ) : null}
          {turnFacts(row, nameOf).map((fact) => <span key={fact} className="today__fact">{fact}</span>)}
          {row.outcome && row.outcome.snippet && row.request ? <span className="today__result" title={row.outcome.snippet}>{row.outcome.snippet}</span> : null}
        </>
      );
    } else {
      actorKey = row.actor;
      main = (
        <>
          <AgentName id={row.actor} link={canLink} className="today__who" />
          <span className="today__fold-facts">{` · ${foldFacts(row, nameOf).join(" · ")}`}</span>
        </>
      );
    }
    const isFold = row.kind === "fold";
    const expanded = isFold && open.has(row.key);
    return (
      <div
        key={item.key}
        ref={measure}
        className={[
          "today__row",
          `today__row--${row.kind}`,
          depth ? "today__row--nested" : "",
          selected ? "is-selected" : "",
          row.severity !== "info" ? `today__row--${row.severity}` : "",
          "cc-reveal-host",
        ].filter(Boolean).join(" ")}
        data-testid={`timeline-story-row:${storyRowTestKey(row)}`}
        data-severity={row.severity}
        role="listitem"
      >
        <time className="today__time" dateTime={new Date(time).toISOString()} title={formatAbsoluteTime(time)}>
          {formatClockTime(time)}
        </time>
        <span className="today__rail">
          <StatusMark tone={markTone} label={row.severity === "crit" ? "Failed" : row.severity === "warn" ? "Needs attention" : undefined} />
        </span>
        <span className="today__content">
          <span className="today__lead">
            {actorKey ? <AgentAvatar name={nameOf(actorKey)} size={18} live={row.kind === "turn" && !row.outcome && isLive(row.actor)} /> : null}
            <span className="today__text">{main}</span>
          </span>
          {meta ? <span className="today__meta">{meta}</span> : null}
        </span>
        <span className="today__actions">
          {isFold ? (
            <IconButton
              size="sm"
              glyph={expanded ? "collapse" : "expand"}
              label={expanded ? "Fold these events" : "Show these events"}
              aria-expanded={expanded}
              onClick={() => toggleOpen(row.key)}
              data-testid={`timeline-story-fold:${row.key}`}
            />
          ) : null}
          {row.kind !== "fold" && row.severity === "crit" && actorKey && canOpenAgent ? (
            <Button size="sm" variant="ghost" className="today__open-chat" onClick={() => openChat(actorKey!)}>
              Open chat
            </Button>
          ) : null}
          {row.kind === "event" && row.entry.frame.event === "approval_pending" && canOpenApproval ? (
            <Button size="sm" className="today__review" onClick={() => openApproval(String((row.entry.frame.data as { pending_id?: string })?.pending_id ?? ""))}>
              Review
            </Button>
          ) : null}
          <IconButton
            reveal
            quiet
            size="sm"
            glyph="arrow-right"
            label="Show details"
            className="today__details"
            aria-pressed={selected}
            onClick={() => setSelection(selected ? null : { kind: "row", key: row.key })}
            data-testid={`timeline-story-open:${row.key}`}
          />
        </span>
      </div>
    );
  };

  const drawer = comparing ? coordination && (
    <CoordinationTrends
      input={coordination}
      agents={agents}
      initialAgent={located}
      nameOf={nameOf}
      range={range}
      coverage={history.coverage}
      onClose={() => setSelection(null)}
    />
  ) : selection ? (
    <TodayDrawer
      nearby={selection.group && <NearbyMarks group={selection.group} onSelect={onLaneSelect} />}
      row={selectedRow}
      span={selectedSpan}
      nameOf={nameOf}
      canLink={canLink}
      agent={selectedRow?.actor ? agentsByKey.get(selectedRow.actor) : selectedSpan ? agentsByKey.get(selectedSpan.agent) : undefined}
      live={selectedRow?.actor ? isLive(selectedRow.actor) : selectedSpan ? isLive(selectedSpan.agent) : false}
      onClose={() => setSelection(null)}
      onOpenChat={canOpenAgent ? openChat : undefined}
      onOpenDetails={canOpenAgent ? openDetails : undefined}
      onOpenApproval={canOpenApproval ? openApproval : undefined}
    />
  ) : null;

  const main = (
    <div className={cx("today__main", short && "is-short", short && !chartOpen && !partial && hasChart && "is-inline")}>
      {hasLanes ? (
      <section className="today__lanes" aria-label="Day lanes">
        <div className={cx("today__lane-controls", !showPicker && !offerFit && chartOpen && lanes.lanes.length > 0 && "is-inline")}>
          {hasChart ? (
            <button type="button" aria-label="Agent activity" aria-expanded={chartOpen} aria-controls={chartId}
              onClick={() => setChartChoice(!chartOpen)}>
              <KitGlyph name="chevron" /> <span><span className="today__lane-prefix">Agent </span>activity</span>
            </button>
          ) : <span>Agent activity</span>}
          {offerFit && (
            <button type="button" className="today__fit-time" data-testid="timeline-fit-time"
              aria-controls={chartId} aria-pressed={fitTime} aria-label={fitTime ? `Reset chart time, showing ${axisLabel}` : "Fit time to activity"}
              title={fitTime ? `${axisLabel} · Show full time range` : "Zoom the chart to fit activity"}
              onClick={() => { setChartChoice(true); setFitTime(current => !current); }}>
              <KitGlyph name={fitTime ? "zoom-out" : "zoom-in"} />
              <span>{fitTime ? "Reset" : "Fit time"}</span>
            </button>
          )}
          {showPicker && (
            <ActivityAgentPicker
              agents={agents} identities={lanes.ranked} nameOf={nameOf} value={located} mode="timeline"
              coverage={history.coverage}
              onChange={agent => { setLocated(agent); movePage(0); }}
            />
          )}
          {showPager && chartOpen && (
            <PageControls index={lanes.page} total={lanes.pages} label="agents" onChange={movePage}>
              {firstLane}–{lastLane} of {lanes.ranked.length}
            </PageControls>
          )}
        </div>
        <div id={chartId} className="today__lane-chart" hidden={!chartOpen || !hasChart} onFocusCapture={() => setChartChoice(true)}>
          {fitTime && chartOpen && <span className="today__fit-range" aria-hidden="true">{axisLabel}</span>}
          {chartOpen && lanes.lanes.length ? (
            <ActivityChart
              lanes={laneRows}
              spans={lanes.spans}
              links={lanes.links}
              marks={lanes.marks}
              problems={lanes.problems}
              start={axis.start}
              end={axis.end}
              now={nowMs}
              laneHeight={laneHeight}
              labelWidth="auto"
              label={`${plural(lanes.lanes.length, "lane")}, ${plural(lanes.spans.length, "turn")}, ${plural(lanes.links.length, "message")} and ${plural(lanes.problems.length, "problem")} ${windowWords}${fitTime ? `, chart ${axisLabel}` : ""}`}
              onSelect={onLaneSelect}
              onSelectGroup={onLaneSelect}
              selectedId={selectedLaneId}
              testIdPrefix="timeline"
            />
          ) : chartOpen && firstLoad ? (
            <LoadingState variant="timeline" label="Loading today's activity" />
          ) : null}
        </div>
      </section>
      ) : null}
      {partial ? (
        <Notice tone="info" flush testId="timeline-partial">
          {`Showing activity since ${formatClockTime(oldestLoaded!)}, when this console connected. Earlier events load per agent.`}
        </Notice>
      ) : null}
      <FilterBar
        className="today__filters"
        ariaLabel="Filter today"
        search={{ label: "Search today", value: query, onChange: setQuery, placeholder: short ? "Search" : "Search today", testId: "timeline-search" }}
        afterSearch={short && (
          <SelectField
            label="Event type" variant="chip" showLabel={false} value={filter}
            className={cx("today__event-type", filter !== "all" && "is-pressed")} testId="timeline-event-type"
            options={STORY_FILTERS.map(option => ({
              value: option.id, label: `${option.label} (${counts[option.id].toLocaleString()})`,
            }))}
            onChange={value => setFilter(value as StoryFilter)}
          />
        )}
        chips={short ? undefined : STORY_FILTERS.map((option) => ({
          label: option.label,
          count: counts[option.id],
          pressed: filter === option.id,
          tone: option.id === "problems" && counts.problems ? ("crit" as const) : undefined,
          onToggle: (on: boolean) => setFilter(on ? option.id : "all"),
          testId: `timeline-filter:${option.id}`,
        }))}
        modified={filter !== "all" || Boolean(query)}
        onClear={() => {
          setFilter("all");
          setQuery("");
        }}
      />
      <div className="today__story" ref={storyRef}>
        {items.length ? (
          <VirtualRows items={items} estimate={estimate} density={density} scrollRef={scrollRef} listRef={storyRef} preserveAnchor>
            {({ start, end, padTop, padBottom, minHeight, measureRef }) => (
              <div role="list" aria-label="The day's events, newest first" style={{ minHeight }}>
                <div style={{ height: padTop }} aria-hidden="true" />
                {items.slice(start, end).map((item) =>
                  item.kind === "hour" ? (
                    <div key={item.key} ref={measureRef(item.key)} className="today__hour" role="presentation" data-testid={`timeline-hour:${item.startMs}`}>
                      <span className="today__hour-label">{formatClockTime(item.startMs)}</span>
                      <span className="today__hour-count">{plural(item.count, "event")}</span>
                    </div>
                  ) : renderStoryRow(item, measureRef(item.key)),
                )}
                <div style={{ height: padBottom }} aria-hidden="true" />
              </div>
            )}
          </VirtualRows>
        ) : firstLoad ? (
          <LoadingState variant="rows" rows={6} label="Loading today's activity" />
        ) : entries.length ? (
          <EmptyState
            kind="filtered"
            illustration="search"
            inline
            title={query ? `Nothing ${windowWords} matches "${query}"` : `No ${STORY_FILTERS.find((option) => option.id === filter)?.label.toLowerCase()} ${windowWords}`}
            action={<Button size="sm" onClick={() => { setFilter("all"); setQuery(""); }}>Clear filters</Button>}
          />
        ) : (
          <EmptyState
            illustration="timeline"
            title={history.coverage && history.coverage.read < history.coverage.total
              ? `No events loaded ${windowWords}`
              : view === "day" ? "Nothing has happened yet today" : `Nothing has happened ${windowWords}`}
            body={locatedHint ? `${nameOf(located)} · ${locatedHint}` : "Turns, approvals, messages and changes to the team appear here as they happen."}
            action={view !== "day" ? (
              <Button size="sm" onClick={() => { setView("day"); setFitTime(false); }}>Show full day</Button>
            ) : onBrowseAgents && agents?.length ? (
              <Button size="sm" onClick={onBrowseAgents}>Browse agents</Button>
            ) : undefined}
            testId="timeline-empty"
          />
        )}
      </div>
    </div>
  );

  return (
    <PanelShell className="today" testId="timeline-panel" density={density} showTechnicalIds={showTechnicalIds}>
      <PanelHeader
        title="Today"
        summary={summary}
        summaryTestId="timeline-summary"
        freshness={{ at: updatedAt.current.at, updating: loading }}
        refreshing={loading}
        view={{ ariaLabel: "Time span", options: VIEW_OPTIONS, value: view, onChange: next => { setView(next); setFitTime(false); setLanePage(0); }, testId: "timeline-view" }}
        tools={loadHistory ? (
          <IconButton label="Refresh today" glyph="refresh" busy={refreshing} onClick={history.refresh} data-testid="timeline-refresh" />
        ) : undefined}
        menu={{ label: "More actions for Today", items: menuItems, triggerTestId: "timeline-menu" }}
      />
      <GlanceStrip ariaLabel="Today at a glance" testId="timeline-glance" className="today__glance">
        <FigureTile
          label="Turns started"
          value={totals.turnsStarted}
          trend={turnTrend}
          trendLive={workingNow > 0}
          trendLabel={`Turns started per ${bins.binMs >= 3_600_000 ? plural(bins.binMs / 3_600_000, "hour") : `${bins.binMs / 60_000} minutes`} ${windowWords}`}
          foot={workingNow ? `${workingNow} working now` : `${plural(totals.turnsFinished, "turn")} finished`}
          testId="timeline-glance:turns"
        />
        <FigureTile
          label="Messages between agents"
          value={messageCount}
          foot={traffic[0] ? `${nameOf(traffic[0].from)} to ${nameOf(traffic[0].to)}: ${traffic[0].count}` : "none yet"}
          testId="timeline-glance:messages"
        />
        <FigureTile
          label="Tools used"
          value={totals.toolCalls}
          foot={toolProblems ? plural(toolProblems, "tool problem") + (coordination ? " · Coordination" : "")
            : coordination ? "Coordination" : "no tool problems"}
          onActivate={coordination ? toggleCoordination : undefined}
          pressed={comparing}
          title={coordination ? "Compare coordination calls by agent" : undefined}
          testId="timeline-glance:tools"
        />
        <FigureTile
          label="Problems"
          tone={crit ? "crit" : warn ? "warn" : undefined}
          value={crit + warn}
          foot={crit + warn
            ? joinWords([crit ? plural(crit, "failure") : null, warn ? plural(warn, "warning") : null])
            : "nothing went wrong"}
          onActivate={() => setFilter(filter === "problems" ? "all" : "problems")}
          pressed={filter === "problems"}
          title="Show only problems"
          testId="timeline-glance:problems"
        />
      </GlanceStrip>
      <PanelBody className="today__body">
        <DrawerLayout
          main={main}
          drawer={drawer}
          open={Boolean(selection && drawer)}
          onClose={() => setSelection(null)}
          persistKey="timeline"
          backLabel="Today"
          testId="timeline-layout"
        />
      </PanelBody>
    </PanelShell>
  );
});

/** A pending approval as a Today event: the agent asked, a person decides. */
function approvalEntry(approval: PendingApprovalLike, expiredThrough: number): ActivityEntry[] {
  if (approval.status && approval.status !== "pending") return [];
  const atMs = approval.createdAtMs;
  if (!atMs) return [];
  const actor = approval.actorId?.trim() || approval.origin?.identity?.trim() || null;
  const frame: ConsoleFrame = {
    id: `approval:${approval.pendingId}`,
    event: "approval_pending",
    ...(actor ? { identity: actor } : {}),
    ...(approval.origin?.interactionId ? { interactionId: approval.origin.interactionId } : {}),
    timestampMs: atMs,
    data: { pending_id: approval.pendingId, action: approval.action, deadline_at_ms: approval.deadlineAtMs, risk_tier: approval.riskTier },
  };
  const overdue = approval.deadlineAtMs !== undefined && approval.deadlineAtMs <= expiredThrough;
  const classified = classifyFrame(frame);
  return [{
    key: `approval:${approval.pendingId}`,
    rowKey: `approval:${approval.pendingId}:0`,
    frame,
    frames: [frame],
    atMs,
    classified,
    family: "approval",
    familyWord: "Approval",
    severity: "info",
    tone: overdue ? "crit" : "warn",
    title: "Approval requested",
    segments: [{ agent: actor }, " asked for approval"],
    ...(approval.action ? { snippet: approval.action } : {}),
    actor,
    ...(approval.origin?.interactionId ? { interactionId: approval.origin.interactionId } : {}),
  }];
}

function spanStateWords(state: string | undefined): { word: string; tone: Tone } {
  switch (state) {
    case "live": return { word: "Working", tone: "live" };
    case "failed": return { word: "Failed", tone: "crit" };
    case "cancelled": return { word: "Stopped", tone: "neutral" };
    default: return { word: "Finished", tone: "ok" };
  }
}

/** The day's detail drawer: a turn (its request, what it did, how it
 * ended), an event, or a folded run of events. */
function TodayDrawer({
  nearby,
  row,
  span,
  nameOf,
  canLink,
  agent,
  live,
  onClose,
  onOpenChat,
  onOpenDetails,
  onOpenApproval,
}: {
  nearby?: React.ReactNode;
  row?: StoryRow;
  span?: { id: string; agent: string; start: number; end?: number; state: string; ticks: number[]; runId?: string; interactionId?: string };
  nameOf: (key: string) => string;
  canLink: boolean;
  agent?: ConsoleAgent;
  live: boolean;
  onClose: () => void;
  onOpenChat?: (identity: string) => void;
  onOpenDetails?: (identity: string) => void;
  onOpenApproval?: (pendingId: string) => void;
}) {
  const actor = row?.actor ?? span?.agent ?? null;
  const health = agent ? agentHealth(agent, { openRun: live }) : null;
  const actions = actor ? (
    <>
      {onOpenChat ? (
        <Button variant="primary" size="sm" onClick={() => onOpenChat(actor)}>
          <KitGlyph name="chat" />
          Open chat
        </Button>
      ) : null}
      {onOpenDetails ? <Button size="sm" onClick={() => onOpenDetails(actor)}>Details</Button> : null}
    </>
  ) : null;

  if (row?.kind === "turn" || (!row && span)) {
    const turn = row?.kind === "turn" ? row : undefined;
    const outcome = turn ? turnOutcomeWords(turn) : null;
    const status = span ? spanStateWords(span.state) : turn?.outcome
      ? turn.outcome.severity === "crit" ? { word: "Failed", tone: "crit" as Tone } : { word: outcome?.text === "replied" ? "Finished" : outcome?.text ?? "Finished", tone: (outcome?.tone ?? "ok") as Tone }
      : live ? { word: "Working", tone: "live" as Tone } : { word: "No reply yet", tone: "neutral" as Tone };
    const start = span?.start ?? turn?.startMs ?? 0;
    const end = span?.end ?? turn?.outcome?.atMs;
    const name = actor ? nameOf(actor) : "System";
    return (
      <DetailDrawer
        title={`${name}'s turn`}
        mark={actor ? <AgentAvatar name={name} size={28} live={status.tone === "live"} /> : undefined}
        status={<StatusPill tone={status.tone}>{status.word}</StatusPill>}
        subtitle={joinWords([
          `${formatClockTime(start)}${end ? `-${formatClockTime(end)}` : ""}`,
          end && start ? formatDuration(end - start) : status.tone === "live" ? "still running" : null,
          health && health.kind !== "healthy" && health.kind !== "working" ? health.word : null,
        ])}
        onClose={onClose}
        actions={actions}
        technical={[
          { label: "Interaction", value: turn?.interactionId ?? span?.interactionId },
          { label: "Run", value: turn?.outcome?.runId ?? turn?.entries.find((entry) => entry.runId)?.runId ?? span?.runId },
          { label: "Session", value: turn?.entries.find((entry) => entry.frame.sessionId)?.frame.sessionId },
          turn ? { label: "Events", value: turn.entries.length, plain: true } : null,
        ]}
        testId="timeline-drawer"
      >
        {nearby}
        {turn?.request ? (
          <DrawerSection label="Request">
            <p className="today__drawer-text"><Sentence entry={turn.request} link={canLink} /></p>
            {turn.request.snippet ? <p className="today__drawer-quote">{turn.request.snippet}</p> : null}
          </DrawerSection>
        ) : null}
        {turn ? (
          <DrawerSection label="What happened" count={turn.entries.length}>
            <ol className="today__drawer-list">
              {turn.entries.map((entry) => (
                <li key={entry.key} className="today__drawer-item" data-severity={entry.severity}>
                  <time className="today__time" dateTime={new Date(entry.atMs).toISOString()}>{formatClockTime(entry.atMs)}</time>
                  <StatusMark tone={entry.severity === "crit" ? "crit" : entry.severity === "warn" ? "warn" : entry.tone === "ok" ? "ok" : "neutral"} />
                  <span className="today__drawer-words">
                    <Sentence entry={entry} link={canLink} />
                    {entry.snippet && entry !== turn.request ? <span className="today__snippet">{`: ${entry.snippet}`}</span> : null}
                  </span>
                </li>
              ))}
            </ol>
          </DrawerSection>
        ) : span ? (
          <DrawerSection label="What happened">
            <p className="today__drawer-text">
              {span.ticks.length ? plural(span.ticks.length, "tool call") : "No tool calls"} in this turn. Its events load with the agent's history.
            </p>
          </DrawerSection>
        ) : null}
      </DetailDrawer>
    );
  }

  if (row?.kind === "fold") {
    const fold: StoryFold = row;
    const name = nameOf(fold.actor);
    const entries = fold.rows.flatMap(rowEntries);
    return (
      <DetailDrawer
        title={name}
        mark={<AgentAvatar name={name} size={28} live={live} />}
        status={health ? <StatusPill tone={health.tone === "live" ? "live" : health.tone}>{health.word}</StatusPill> : undefined}
        subtitle={joinWords([`${formatClockTime(fold.startMs)}-${formatClockTime(fold.atMs)}`, foldFacts(fold, nameOf).join(" · ")])}
        onClose={onClose}
        actions={actions}
        testId="timeline-drawer"
      >
        <DrawerSection label="Events" count={entries.length}>
          <ol className="today__drawer-list">
            {entries.slice().reverse().map((entry) => (
              <li key={entry.key} className="today__drawer-item">
                <time className="today__time" dateTime={new Date(entry.atMs).toISOString()}>{formatClockTime(entry.atMs)}</time>
                <StatusMark tone={entry.tone === "ok" ? "ok" : "neutral"} />
                <span className="today__drawer-words">
                  <Sentence entry={entry} link={canLink} />
                  {entry.snippet ? <span className="today__snippet">{`: ${entry.snippet}`}</span> : null}
                </span>
              </li>
            ))}
          </ol>
        </DrawerSection>
      </DetailDrawer>
    );
  }

  if (row?.kind === "event") {
    const entry = row.entry;
    const pendingId = entry.frame.event === "approval_pending" ? String((entry.frame.data as { pending_id?: string })?.pending_id ?? "") : "";
    const tone: Tone = entry.severity === "crit" ? "crit" : entry.severity === "warn" ? "warn" : entry.tone;
    const word = entry.severity === "crit" ? "Failed" : entry.severity === "warn" ? "Needs attention" : pendingId ? "Waiting" : entry.familyWord;
    return (
      <DetailDrawer
        title={entry.title}
        mark={<StatusMark tone={tone} size="md" />}
        status={<StatusPill tone={tone}>{word}</StatusPill>}
        subtitle={<RelativeTime value={entry.atMs} prefix={`${formatClockTime(entry.atMs)} ·`} />}
        onClose={onClose}
        actions={(
          <>
            {pendingId && onOpenApproval ? (
              <Button variant="primary" size="sm" onClick={() => onOpenApproval(pendingId)}>Review</Button>
            ) : null}
            {actions}
          </>
        )}
        technical={[
          { label: "Event", value: entry.frame.event, plain: true },
          { label: "Frame", value: entry.frame.id },
          { label: "Interaction", value: entry.interactionId },
          { label: "Run", value: entry.runId },
          entry.frames.length > 1 ? { label: "Copies", value: entry.frames.length, plain: true } : null,
        ]}
        testId="timeline-drawer"
      >
        {nearby}
        <DrawerSection label="What happened">
          <p className="today__drawer-text"><Sentence entry={entry} link={canLink} /></p>
          {entry.snippet ? <p className="today__drawer-quote">{entry.snippet}</p> : null}
        </DrawerSection>
        {entry.actor || entry.target ? (
          <DrawerSection label={entry.target ? "Between" : "Agent"}>
            <span className="today__drawer-agents">
              {entry.actor ? <AgentName id={entry.actor} avatar={22} link={canLink} /> : null}
              {entry.actor && entry.target ? <KitGlyph name="arrow-right" className="today__drawer-arrow" /> : null}
              {entry.target ? <AgentName id={entry.target} avatar={22} link={canLink} /> : null}
            </span>
          </DrawerSection>
        ) : null}
      </DetailDrawer>
    );
  }

  return (
    <DetailDrawer title="Not in view" onClose={onClose} testId="timeline-drawer">
      {nearby}
      <p className="today__drawer-text">This event is outside the time span shown.</p>
    </DetailDrawer>
  );
}
