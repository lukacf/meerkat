import { compareDisplayNames } from "../../../packages/console-core/src/display-order";
import React from "react";
import type { ConsoleAgent, ConsoleFrame } from "../types";
import {
  AgentAvatar,
  AgentName,
  Button,
  EmptyState,
  FilterBar,
  GlanceStrip,
  KitGlyph,
  PanelHeader,
  PanelShell,
  SelectField,
  StatusMark,
  TechnicalDetails,
  TechnicalId,
  agentDisplayName,
  formatAbsoluteTime,
  formatShortDate,
  formatTimeRange,
  plural,
  standardPanelMenu,
  useConsoleNavigation,
  usePanelDensity,
  usePanelPreference,
  useShowTechnicalIds,
  EMPTY_AGENT_DIRECTORY,
  type AgentDirectory,
  type MenuEntry,
  type Tone,
} from "../../../packages/console-components/src/panel-kit";
import { SeverityStrip, severityBins, type TimeRange } from "../../../packages/console-components/src/viz/charts/severity-strip";
import {
  createActivityProjection,
  createEntrySearch,
  entrySentence,
  type ActivityEntry,
} from "./activity/activity-model";
import {
  LEVEL_WORDS,
  formatFrameData,
  formatLogDuration,
  formatLogTime,
  groupByInteraction,
  hasStructuredOutput,
  isLogFrameVisible,
  levelCounts,
  logLevel,
  summarizeLogFrame,
  type LogGroup,
  type LogLevel,
} from "./activity/logs-model";
import { useMeasuredWidth } from "../lib/use-element-width";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import { VirtualRows, type VirtualRowsApi } from "../../../packages/console-components/src/panel-kit/virtual-rows";
import { ActivityAgentPicker } from "./activity/agent-picker";
import { historyFact, historyHint } from "./activity/history-coverage";
import { BACKFILL_AGENTS, useHistoryBackfill, type HistoryLoader } from "./activity/use-history-backfill";

export { isLogFrameVisible, logIdentityLabel, sanitizeLogFrameData, summarizeLogFrame } from "./activity/logs-model";

interface LogsPanelProps {
  /** The console's live activity buffer, newest first. */
  frames: ConsoleFrame[];
  /** Only request streaming fragments while inspecting internal events. */
  historyFrames?: readonly ConsoleFrame[] | ((includeDeltas: boolean) => readonly ConsoleFrame[]);
  /** Resolves identity keys to display names; keys show without their kind
   * prefix when absent. */
  agentDirectory?: AgentDirectory;
  /** The roster: whose history to load. */
  agents?: readonly ConsoleAgent[];
  /** Loads one agent's history for the day (the console's identity log). */
  loadHistory?: HistoryLoader;
  /** A value that changes when the set of loaded mobs does: an agent not read while its mob was not loaded is asked again then. */
  loadedMobs?: string;
  /** Opens an agent's chat or details while the console provides no
   * navigation context. */
  onOpenAgent?: (identity: string, how: "details" | "chat") => void;
}

type LevelFilter = "all" | LogLevel;
type NameOf = (key: string) => string;

// Internal boundaries belong to the following bar. Only the end of the
// last bar is inclusive. Remember that end even while live time advances.
type LogRange = TimeRange & { includeEnd: boolean };

function inLogRange(ms: number, range: LogRange): boolean {
  return ms >= range.start && (ms < range.end || (range.includeEnd && ms === range.end));
}

const LEVEL_TONE: Readonly<Record<LogLevel, Tone>> = { info: "neutral", warn: "warn", error: "crit" };
const STRIP_BINS = 60;
const ROW_HEIGHT = { comfortable: 30, compact: 24 } as const;
const NARROW_ROW_HEIGHT = { comfortable: 44, compact: 36 } as const;

type ListItem =
  | { kind: "row"; key: string; entry: ActivityEntry; group?: LogGroup }
  | { kind: "group"; key: string; group: LogGroup };

function levelTone(level: LogLevel): Tone {
  return LEVEL_TONE[level];
}

/** The detail's facts line: who, which event, which interaction, when. */
function DetailFacts({ entry, directory }: { entry: ActivityEntry; directory: AgentDirectory }) {
  const frame = entry.frame;
  const identity = frame.identity?.trim();
  return (
    <div className="logline__facts">
      <span className="logline__fact">
        <span className="logline__fact-label">Agent</span>
        {identity && identity !== "_system" ? (
          <AgentName id={identity} avatar={18} link directory={directory} />
        ) : (
          <span>System</span>
        )}
      </span>
      <span className="logline__fact">
        <span className="logline__fact-label">Event</span>
        <code className="logline__code">{frame.event}</code>
      </span>
      {entry.interactionId ? (
        <span className="logline__fact">
          <span className="logline__fact-label">Interaction</span>
          <TechnicalId value={entry.interactionId} label="interaction ID" />
        </span>
      ) : null}
      {entry.atMs ? (
        <span className="logline__fact">
          <span className="logline__fact-label">Time</span>
          <time dateTime={new Date(entry.atMs).toISOString()} title={formatAbsoluteTime(entry.atMs)}>
            {`${formatShortDate(entry.atMs)} ${formatLogTime(entry.atMs)}`}
          </time>
        </span>
      ) : null}
    </div>
  );
}

/** The source already has a column. Keep other speakers and recipients
 * in the sentence, including an operator asking the source to act. */
function logWords(entry: ActivityEntry, actor: string | null, sentence: string, nameOf: NameOf) {
  const subject = entry.segments[0];
  if (!actor || !subject || typeof subject === "string" || subject.agent !== actor) return sentence;
  const predicate = sentence.slice(nameOf(actor).length);
  return predicate.startsWith(" ") && predicate.trim() ? predicate.trimStart() : sentence;
}

// New events shift the visible positions and the indexes used on click.
// Keep those on the wrappers so the cells only need the immutable entry
// and the current directory.
const LogCells = React.memo(function LogCells({ entry, nameOf }: { entry: ActivityEntry; nameOf: NameOf }) {
  const frame = entry.frame;
  const identity = frame.identity?.trim() || "";
  const source = identity && identity !== "_system" ? nameOf(identity) : null;
  const rowLevel = logLevel(entry);
  const sentence = entrySentence(entry, nameOf);
  const duration = formatLogDuration(entry.durationMs);
  return (
    <>
      <span className="logline__chevron" aria-hidden="true" />
      <span className="logline__t" title={formatAbsoluteTime(entry.atMs) || undefined}>{formatLogTime(entry.atMs)}</span>
      <span className={`logline__lvl logline__lvl--${rowLevel}`}>
        <StatusMark tone={levelTone(rowLevel)} />
        {LEVEL_WORDS[rowLevel]}
      </span>
      <span className="cc-agent logline__src" title={identity || undefined}>
        {source ? <AgentAvatar name={source} size={18} /> : null}
        <span className="cc-agent__name"><NumberedName>{source ?? "System"}</NumberedName></span>
      </span>
      <span className="logline__fam" title={frame.event}>{entry.familyWord}</span>
      <span className="logline__msg" title={entry.snippet ? `${sentence}: ${entry.snippet}` : sentence}>
        <span className="logline__sentence">{logWords(entry, identity, sentence, nameOf)}</span>
        {entry.snippet ? <span className="logline__snippet">{`: ${entry.snippet}`}</span> : null}
        {hasStructuredOutput(frame) ? <span className="logline__badge" title="Carries structured output">structured</span> : null}
      </span>
      <span className="logline__dur">{duration}</span>
    </>
  );
});

const LogDetail = React.memo(function LogDetail({ entry, nameOf, agentDirectory, onOpenAgent }: {
  entry: ActivityEntry;
  nameOf: NameOf;
  agentDirectory: AgentDirectory;
  onOpenAgent?: LogsPanelProps["onOpenAgent"];
}) {
  const navigation = useConsoleNavigation();
  const frame = entry.frame;
  const identity = frame.identity?.trim() || "";
  const lineId = frame.id || entry.rowKey;
  const sentence = entrySentence(entry, nameOf);
  const openChat = (identity: string) => {
    if (navigation?.openAgent) navigation.openAgent(identity, "chat");
    else onOpenAgent?.(identity, "chat");
  };
  const canOpenChat = Boolean(navigation?.openAgent || onOpenAgent);
  return (
    <div className="logline__detail" data-testid={`log-line:${lineId}:detail`}>
      <DetailFacts entry={entry} directory={agentDirectory} />
      <p className="logline__words">
        {sentence}
        {entry.snippet ? <span className="logline__snippet">{`: ${entry.snippet}`}</span> : null}
      </p>
      <code className="logline__summary">{summarizeLogFrame(frame)}</code>
      <pre className="logline__data">{formatFrameData(frame)}</pre>
      <div className="logline__actions">
        {canOpenChat && identity && identity !== "_system" ? (
          <Button size="sm" onClick={() => openChat(identity)} data-testid={`log-line:${lineId}:chat`}>
            <KitGlyph name="chat" />
            Open in chat
          </Button>
        ) : null}
        <TechnicalDetails
          className="logline__tech"
          items={[
            { label: "Frame", value: frame.id },
            { label: "Version", value: frame.frameVersion ?? null, plain: true },
            { label: "Cursor", value: frame.cursor },
            { label: "Run", value: entry.runId },
            { label: "Session", value: frame.sessionId },
            { label: "Source", value: frame.sourceKind, plain: true },
            entry.frames.length > 1 ? { label: "Copies", value: `${entry.frames.length}: ${entry.frames.map((copy) => copy.sourceKind || "live").join(", ")}`, plain: true } : null,
          ]}
        />
      </div>
    </div>
  );
});

// A live update rebuilds group objects. Only their summary fields and
// the lead event determine the contents of a collapsed group.
type GroupCellsProps = Pick<LogGroup, "actor" | "level" | "startMs" | "endMs"> & {
  lead: ActivityEntry;
  count: number;
  nameOf: NameOf;
};

const GroupCells = React.memo(function GroupCells({ lead, actor, level, endMs, startMs, count, nameOf }: GroupCellsProps) {
  const source = actor ? nameOf(actor) : null;
  const span = endMs - startMs;
  return (
    <>
      <span className="logline__chevron" aria-hidden="true" />
      <span className="logline__t">{formatLogTime(endMs)}</span>
      <span className={`logline__lvl logline__lvl--${level}`}>
        <StatusMark tone={levelTone(level)} />
        {LEVEL_WORDS[level]}
      </span>
      <span className="cc-agent logline__src">
        {source ? <AgentAvatar name={source} size={18} /> : null}
        <span className="cc-agent__name"><NumberedName>{source ?? "System"}</NumberedName></span>
      </span>
      <span className="logs__group-words">
        {logWords(lead, actor, entrySentence(lead, nameOf), nameOf)}
      </span>
      <span className="logs__group-meta">
        {plural(count, "event")}
        {span >= 1000 ? ` · ${formatLogDuration(span)}` : ""}
      </span>
    </>
  );
});

// Resolve the requested projection outside the expensive panel. When a
// neighbouring chat streams, its hidden text fragments do not render Logs.
export function LogsPanel({ historyFrames: source, ...props }: LogsPanelProps) {
  const [internal, setInternal] = usePanelPreference<"on" | "off">("meta-console-logs-internal", "off", ["on", "off"]);
  const historyFrames = typeof source === "function" ? source(internal === "on") : source;
  return <LogEvents {...props} historyFrames={historyFrames} source={source} internal={internal} setInternal={setInternal} />;
}

const LogEvents = React.memo(function LogEvents({
  frames,
  historyFrames,
  source,
  internal,
  setInternal,
  agentDirectory = EMPTY_AGENT_DIRECTORY,
  agents,
  loadHistory,
  loadedMobs,
  onOpenAgent,
}: Omit<LogsPanelProps, "historyFrames"> & {
  historyFrames?: readonly ConsoleFrame[];
  source: LogsPanelProps["historyFrames"];
  internal: "on" | "off";
  setInternal: (value: "on" | "off") => void;
}): React.JSX.Element {
  const [density, setDensity] = usePanelDensity("logs");
  const [showTechnicalIds, setShowTechnicalIds] = useShowTechnicalIds("logs");
  const [grouped, setGrouped] = usePanelPreference<"on" | "off">("meta-console-logs-group", "off", ["on", "off"]);
  const [query, setQuery] = React.useState("");
  const [level, setLevel] = React.useState<LevelFilter>("all");
  const [agent, setAgent] = React.useState("");
  const [range, setRange] = React.useState<LogRange | null>(null);
  const [expanded, setExpanded] = React.useState<Set<string>>(() => new Set());
  const [openGroups, setOpenGroups] = React.useState<Set<string>>(() => new Set());
  const [target, setTarget] = React.useState<string | null>(null);
  // A paused list keeps its rows even when the live log corrects the
  // same event. Keep the unfiltered snapshot for "Show internal events".
  const [paused, setPaused] = React.useState<{
    frames: ConsoleFrame[];
    history?: readonly ConsoleFrame[];
    entries: ActivityEntry[];
    internal: "on" | "off";
  } | null>(null);
  const history = useHistoryBackfill(agents, paused ? undefined : loadHistory, loadedMobs, agent);
  const apiRef = React.useRef<VirtualRowsApi>(null);
  const scrolled = React.useRef(false);
  const [reading, setReading] = React.useState<readonly ActivityEntry[] | null>(null);
  const streamRef = React.useRef<HTMLDivElement | null>(null);
  const followRef = React.useRef<HTMLButtonElement | null>(null);
  const nameOf = React.useCallback((key: string) => agentDisplayName(key, agentDirectory) || key, [agentDirectory]);

  const project = React.useMemo(
    () => createActivityProjection({ directory: agentDirectory, includeInternal: internal === "on" }, isLogFrameVisible),
    [agentDirectory, internal],
  );
  const live = React.useMemo(() => project(frames, historyFrames), [project, frames, historyFrames]);
  const frozen = React.useMemo(() => {
    if (!paused) return null;
    if (paused.internal === internal) return paused.entries;
    return createActivityProjection({ directory: agentDirectory, includeInternal: internal === "on" }, isLogFrameVisible)(
      paused.frames, paused.history,
    );
  }, [paused, internal, agentDirectory]);
  const entries = frozen ?? live;

  const loaded = React.useMemo(() => {
    if (!entries.length) return null;
    const oldest = entries[entries.length - 1].atMs;
    const newest = Math.max(entries[0].atMs, paused ? entries[0].atMs : Date.now());
    return { start: oldest, end: Math.max(newest, oldest + 60_000) };
  }, [entries, paused]);

  const activityCounts = React.useMemo(() => {
    const seen = new Map<string, number>();
    for (const entry of entries) {
      const key = entry.frame.identity?.trim();
      if (key && key !== "_system") seen.set(key, (seen.get(key) ?? 0) + 1);
      const actor = entry.actor;
      if (actor && actor !== key && actor !== "_system") seen.set(actor, (seen.get(actor) ?? 0) + 1);
    }
    return seen;
  }, [entries]);
  const searchAgents = Math.max(activityCounts.size, agents?.length ?? 0) > BACKFILL_AGENTS;
  const activityKeys = React.useMemo(() => {
    const keys = Array.from(activityCounts.keys());
    // A selected agent can age out of the live window. Keep its zero
    // count rather than letting a native select fall back to "All agents".
    if (agent && !activityCounts.has(agent)) keys.push(agent);
    // The large picker merges in the roster and sorts once, on opening.
    if (!searchAgents) keys.sort((a, b) => compareDisplayNames(nameOf(a), nameOf(b)));
    return keys;
  }, [activityCounts, agent, nameOf, searchAgents]);

  // Filters before the level: the level chips count within them, and the
  // strip draws them.
  const needle = query.trim().toLowerCase();
  const search = React.useMemo(() => createEntrySearch(nameOf, summarizeLogFrame), [nameOf]);
  const scoped = React.useMemo(() => !agent && !needle ? entries : entries.filter((entry) => {
    if (agent && entry.frame.identity !== agent && entry.actor !== agent) return false;
    return !needle || search(entry, needle);
  }), [entries, agent, needle, search]);
  const inRange = React.useMemo(
    () => (range ? scoped.filter((entry) => inLogRange(entry.atMs, range)) : scoped),
    [scoped, range],
  );
  const counts = React.useMemo(() => levelCounts(inRange), [inRange]);
  const rows = React.useMemo(
    () => (level === "all" ? inRange : inRange.filter((entry) => logLevel(entry) === level)),
    [inRange, level],
  );
  // Arrival order can differ from event time. Corrections and duplicate
  // live/history copies share a logical key. A live reader away from the
  // top only needs to know about arrivals that match the current filters.
  const baseline = frozen ?? reading;
  const known = React.useMemo(() => baseline && new Set(baseline.map(entry => entry.key)), [baseline]);
  const current = frozen ? live : rows;
  const arrivals = React.useMemo(() => {
    if (!known || current === baseline) return 0;
    let count = 0;
    for (const entry of current) if (!known.has(entry.key)) count++;
    return count;
  }, [known, baseline, current]);
  const newWhilePaused = paused ? arrivals : 0;
  const resume = () => {
    if (streamRef.current) streamRef.current.scrollTop = 0;
    scrolled.current = false;
    setReading(null);
    setPaused(null);
    followRef.current?.focus({ preventScroll: true });
  };
  const totals = React.useMemo(() => level === "all" ? counts : levelCounts(rows), [counts, rows, level]);
  const bins = React.useMemo(() => (loaded
    ? severityBins(scoped.filter((entry) => level === "all" || logLevel(entry) === level)
      .map((entry) => ({ t: entry.atMs, severity: entry.severity })), loaded.start, loaded.end, STRIP_BINS)
    : []), [scoped, loaded, level]);
  const stripCounts = React.useMemo(() => bins.reduce((counts, bin) => ({
    events: counts.events + bin.info + bin.warn + bin.crit,
    warn: counts.warn + bin.warn,
    error: counts.error + bin.crit,
  }), { events: 0, warn: 0, error: 0 }), [bins]);

  const groups = React.useMemo(() => grouped === "on" ? groupByInteraction(rows) : null, [rows, grouped]);
  const items = React.useMemo<ListItem[]>(() => {
    if (!groups) return rows.map((entry) => ({ kind: "row" as const, key: entry.rowKey, entry }));
    const list: ListItem[] = [];
    for (const group of groups) {
      if (group.entries.length === 1) {
        list.push({ kind: "row", key: group.entries[0].rowKey, entry: group.entries[0] });
        continue;
      }
      list.push({ kind: "group", key: `group:${group.key}`, group });
      if (openGroups.has(group.key)) {
        for (const entry of group.entries) list.push({ kind: "row", key: entry.rowKey, entry, group });
      }
    }
    return list;
  }, [rows, groups, openGroups]);

  const [measureBody, width] = useMeasuredWidth<HTMLDivElement>();
  const rowHeight = (width > 0 && width < 560 ? NARROW_ROW_HEIGHT : ROW_HEIGHT)[density];
  const estimate = React.useCallback((item: ListItem) =>
    item.kind === "row" && expanded.has(item.key) ? rowHeight + 320 : rowHeight, [rowHeight, expanded]);

  React.useLayoutEffect(() => {
    if (!scrolled.current || !streamRef.current) return;
    streamRef.current.scrollTop = 0;
    scrolled.current = false;
    setReading(null);
  }, [needle, agent, level, range, grouped, internal]);

  React.useEffect(() => {
    if (!target) return undefined;
    const timer = setTimeout(() => setTarget(null), 1600);
    return () => clearTimeout(timer);
  }, [target]);

  // A group or detail at the bottom can be taller than the viewport.
  // Align its header before expanding so it keeps focus as rows mount.
  const makeRoom = (index: number, button: HTMLButtonElement) => {
    const stream = streamRef.current;
    if (!stream || !apiRef.current) return;
    const viewport = stream.getBoundingClientRect();
    const row = button.getBoundingClientRect();
    const item = items[index];
    const needed = item.kind === "group" ? Math.min(3, item.group.entries.length) * rowHeight : 180;
    if (row.top >= viewport.top && row.bottom + needed <= viewport.bottom) return;
    apiRef.current.scrollToIndex(index);
  };
  const toggle = (key: string) =>
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  const toggleGroup = (key: string) =>
    setOpenGroups((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  const showBin = (index: number) => {
    const bin = bins[index];
    if (!bin) return;
    const times = { ...bin, includeEnd: index === bins.length - 1 };
    const position = items.findIndex((item) => item.kind === "row"
      ? inLogRange(item.entry.atMs, times)
      : !openGroups.has(item.group.key) && item.group.entries.some(entry => inLogRange(entry.atMs, times)));
    if (position < 0) return;
    setTarget(items[position].key);
    apiRef.current?.scrollToIndex(position, "center");
  };
  const clearFilters = () => {
    setQuery("");
    setLevel("all");
    setAgent("");
    setRange(null);
  };
  const filtered = Boolean(query) || level !== "all" || Boolean(agent) || Boolean(range);
  const follow = paused === null;

  const menuItems: MenuEntry[] = standardPanelMenu({
    viewOptions: [
      {
        kind: "checkbox",
        id: "group",
        label: "Group by interaction",
        checked: grouped === "on",
        onChange: (on) => setGrouped(on ? "on" : "off"),
        testId: "logs-menu:group",
      },
      {
        kind: "checkbox",
        id: "internal",
        label: "Show internal events",
        checked: internal === "on",
        onChange: (on) => setInternal(on ? "on" : "off"),
        testId: "logs-menu:internal",
      },
    ],
    density,
    onDensityChange: setDensity,
    showTechnicalIds,
    onShowTechnicalIdsChange: setShowTechnicalIds,
    getCopyData: () => rows.slice(0, 500).map((entry) => ({
      at: new Date(entry.atMs).toISOString(),
      level: logLevel(entry),
      agent: entry.frame.identity ?? null,
      event: entry.frame.event,
      sentence: entrySentence(entry, nameOf),
      snippet: entry.snippet ?? null,
      interaction_id: entry.interactionId ?? null,
      frame_id: entry.frame.id,
    })),
    onRefresh: loadHistory && !paused ? history.refresh : undefined,
    testIdPrefix: "logs",
  });

  const renderRow = (item: Extract<ListItem, { kind: "row" }>, index: number) => {
    const { entry } = item;
    const frame = entry.frame;
    const rowLevel = logLevel(entry);
    const isOpen = expanded.has(item.key);
    const lineId = frame.id || item.key;
    return (
      <div
        key={item.key}
        className={[
          "logline",
          `logline--${rowLevel}`,
          isOpen ? "is-open" : "",
          item.group ? "logline--in-group" : "",
          target === item.key ? "is-target" : "",
        ].filter(Boolean).join(" ")}
        data-testid={`log-line:${lineId}`}
      >
        <button
          type="button"
          className="logline__row"
          onClick={event => {
            if (!isOpen) makeRoom(index, event.currentTarget);
            toggle(item.key);
          }}
          aria-expanded={isOpen}
          data-testid={`log-line:${lineId}:toggle`}
        >
          <LogCells entry={entry} nameOf={nameOf} />
        </button>
        {isOpen ? (
          <LogDetail entry={entry} nameOf={nameOf} agentDirectory={agentDirectory} onOpenAgent={onOpenAgent} />
        ) : null}
      </div>
    );
  };

  const renderGroup = (item: Extract<ListItem, { kind: "group" }>, index: number) => {
    const { group } = item;
    const open = openGroups.has(group.key);
    const lead = group.entries[group.entries.length - 1];
    return (
      <div
        key={item.key}
        className={["logs__group", `logs__group--${group.level}`, open ? "is-open" : "", target === item.key ? "is-target" : ""].filter(Boolean).join(" ")}
        data-testid={`logs-group:${group.interactionId ?? group.key}`}
      >
        <button type="button" className="logs__group-row" aria-expanded={open} onClick={event => {
          if (!open) makeRoom(index, event.currentTarget);
          toggleGroup(group.key);
        }}>
          <GroupCells lead={lead} actor={group.actor} level={group.level} startMs={group.startMs}
            endMs={group.endMs} count={group.entries.length} nameOf={nameOf} />
        </button>
      </div>
    );
  };

  const timeLabel = range && formatTimeRange(range);
  const summaryFacts = [
    { key: "events", text: filtered ? `${rows.length.toLocaleString()} of ${plural(entries.length, "event")}` : plural(entries.length, "event") },
    historyFact(history.coverage, agent, nameOf),
    totals.warn ? { key: "warn", text: plural(totals.warn, "warning"), tone: "warn" as const } : null,
    totals.error ? { key: "error", text: plural(totals.error, "error"), tone: "crit" as const } : null,
    {
      key: "follow",
      text: follow ? "Live" : "Paused",
      tone: follow ? ("live" as const) : undefined,
      announce: false,
    },
  ];

  return (
    <PanelShell className="logs" testId="logs-panel" density={density} showTechnicalIds={showTechnicalIds}>
      <PanelHeader
        title="Logs"
        summary={summaryFacts}
        summaryTestId="logs-summary"
        refreshing={history.loading}
        actions={(
          <>
            {timeLabel ? (
              <Button
                size="sm"
                className="logs__range"
                data-testid="logs-range"
                title={`Clear the time range ${timeLabel}`}
                aria-label={`Clear the time range ${timeLabel}`}
                onClick={() => setRange(null)}
              >
                <span>{timeLabel}</span>
                <KitGlyph name="close" />
              </Button>
            ) : null}
            {follow && reading && arrivals > 0 ? (
              <Button
                size="sm"
                className="logs__jump"
                aria-label={`Jump to latest, ${plural(arrivals, "new event")}`}
                title="Jump to the latest matching event"
                onClick={resume}
                data-testid="logs-new"
              >
                <KitGlyph name="arrow-right" />
                {arrivals.toLocaleString()} new
              </Button>
            ) : null}
            <Button
              size="sm"
              className="logs__follow"
              ref={followRef}
              title={follow ? "Pause here while new events arrive" : "Resume following new events"}
              aria-label={follow ? "Pause live updates" : newWhilePaused ? `Resume live updates, ${plural(newWhilePaused, "new event")}` : "Resume live updates"}
              onClick={() => {
                if (paused) resume();
                else setPaused({ frames, history: typeof source === "function" ? source(true) : source, entries, internal });
              }}
              data-testid="logs-follow"
            >
              <StatusMark tone={follow ? "live" : "neutral"} />
              {follow ? "Pause" : "Resume"}
              {!follow && newWhilePaused ? <span className="cc-count">{newWhilePaused.toLocaleString()} new</span> : null}
            </Button>
          </>
        )}
        menu={{ label: "More actions for Logs", items: menuItems, triggerTestId: "logs-menu" }}
      />
      {loaded ? (
        <GlanceStrip className="logs__strip" ariaLabel="Activity by time" disclosureLabel="chart">
          <SeverityStrip
            bins={bins}
            start={loaded.start}
            end={loaded.end}
            now={follow ? loaded.end : undefined}
            range={range}
            onRange={next => setRange(next && { ...next, includeEnd: next.end === loaded.end })}
            onBinActivate={(index) => showBin(index)}
            label={`${plural(stripCounts.events, "event")} over ${formatTimeRange(loaded)}, ${plural(stripCounts.warn, "warning")}, ${plural(stripCounts.error, "error")}. Drag to pick a time range.`}
            testIdPrefix="logs"
          />
        </GlanceStrip>
      ) : null}
      <FilterBar
        className="logs__toolbar"
        ariaLabel="Filter logs"
        search={{ label: "Search events and text", value: query, onChange: setQuery, placeholder: "Search events and text", testId: "logs-search" }}
        afterSearch={searchAgents ? (
          <ActivityAgentPicker agents={agents} identities={activityKeys} counts={activityCounts}
            nameOf={nameOf} value={agent} mode="logs" onChange={setAgent} paused={Boolean(paused)}
            coverage={history.coverage} />
        ) : (
          <SelectField
            label="Agent"
            showLabel={false}
            variant="chip"
            className={agent ? "logs__agent is-pressed" : "logs__agent"}
            value={agent}
            onChange={(value) => setAgent(value)}
            testId="logs-agent-filter"
            options={[
              { value: "", label: "All agents" },
              ...activityKeys.map(key => ({ value: key, label: `${nameOf(key)} (${activityCounts.get(key) ?? 0})` })),
            ]}
          />
        )}
        chips={[
          { label: "All", count: inRange.length, pressed: level === "all", onToggle: () => setLevel("all"), testId: "logs-level:all" },
          { label: "Info", count: counts.info, pressed: level === "info", onToggle: (on) => setLevel(on ? "info" : "all"), testId: "logs-level:info" },
          { label: "Warnings", count: counts.warn, tone: "warn", pressed: level === "warn", onToggle: (on) => setLevel(on ? "warn" : "all"), testId: "logs-level:warn" },
          { label: "Errors", count: counts.error, tone: "crit", pressed: level === "error", onToggle: (on) => setLevel(on ? "error" : "all"), testId: "logs-level:error" },
        ]}
        modified={filtered}
        onClear={clearFilters}
      />
      <div className="logs__body" ref={measureBody}>
        <div className="logs__stream" ref={streamRef} onScroll={event => {
          const away = event.currentTarget.scrollTop > 0;
          if (away === scrolled.current) return;
          scrolled.current = away;
          setReading(away ? rows : null);
        }}>
          {items.length > 0 ? (
            <VirtualRows items={items} estimate={estimate} density={density} scrollRef={streamRef} apiRef={apiRef} preserveAnchor>
              {({ start, end, padTop, padBottom, minHeight, measureRef }) => (
                <div className="logs__list" role="list" aria-label="Events, newest first" style={{ minHeight }}>
                  <div className="logs__pad" style={{ height: padTop }} aria-hidden="true" />
                  {items.slice(start, end).map((item, index) => (
                    <div role="listitem" key={item.key} ref={measureRef(item.key)} className="logs__item" aria-posinset={start + index + 1} aria-setsize={items.length}>
                      {item.kind === "row" ? renderRow(item, start + index) : renderGroup(item, start + index)}
                    </div>
                  ))}
                  <div className="logs__pad" style={{ height: padBottom }} aria-hidden="true" />
                </div>
              )}
            </VirtualRows>
          ) : filtered ? (
            <EmptyState
              kind="filtered"
              illustration="search"
              title="No matching events"
              body={historyHint(history.coverage?.states.get(agent)) || "Nothing in the log matches these filters."}
              action={<Button size="sm" onClick={clearFilters}>Clear filters</Button>}
            />
          ) : (
            <EmptyState
              illustration="timeline"
              title="No events yet"
              body="Events from agents and the console appear here as they happen."
            />
          )}
        </div>
      </div>
    </PanelShell>
  );
});
