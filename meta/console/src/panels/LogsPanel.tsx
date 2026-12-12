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
  NewItemsPill,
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
  buildActivityEntries,
  createEntrySearch,
  entrySentence,
  mergeFrameSources,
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

// Internal boundaries belong to the following bar. Only the end of the
// last bar is inclusive. Remember that end even while live time advances.
type LogRange = TimeRange & { includeEnd: boolean };

function inLogRange(ms: number, range: LogRange): boolean {
  return ms >= range.start && (ms < range.end || (range.includeEnd && ms === range.end));
}

const LEVEL_TONE: Readonly<Record<LogLevel, Tone>> = { info: "neutral", warn: "warn", error: "crit" };
const STRIP_BINS = 60;
const ROW_HEIGHT = { comfortable: 30, compact: 24 } as const;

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
  const navigation = useConsoleNavigation();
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
  // Paused keeps the frames shown when the operator paused, so rows stop
  // moving while they read; following live shows every new frame.
  const [paused, setPaused] = React.useState<{ frames: ConsoleFrame[]; history?: readonly ConsoleFrame[] } | null>(null);
  const history = useHistoryBackfill(agents, paused ? undefined : loadHistory, loadedMobs, agent);
  const apiRef = React.useRef<VirtualRowsApi>(null);
  const scrolled = React.useRef(false);
  const streamRef = React.useRef<HTMLDivElement | null>(null);
  const nameOf = React.useCallback((key: string) => agentDisplayName(key, agentDirectory) || key, [agentDirectory]);

  const liveFrames = paused?.frames ?? frames;
  const liveHistory = paused ? paused.history : historyFrames;
  const merged = React.useMemo(
    () => mergeFrameSources(liveFrames, liveHistory).filter(isLogFrameVisible),
    [liveFrames, liveHistory],
  );
  const entries = React.useMemo(
    () => buildActivityEntries(merged, { directory: agentDirectory, includeInternal: internal === "on" }),
    [merged, agentDirectory, internal],
  );
  // While paused, the events that arrived since, for the "N new" pill.
  const newWhilePaused = React.useMemo(() => {
    if (!paused) return 0;
    const newest = entries[0]?.atMs ?? 0;
    const current = mergeFrameSources(frames, historyFrames).filter((frame) => isLogFrameVisible(frame) && (frame.timestampMs ?? 0) > newest);
    return buildActivityEntries(current, { directory: agentDirectory, includeInternal: internal === "on" }).length;
  }, [paused, entries, frames, historyFrames, agentDirectory, internal]);

  const loaded = React.useMemo(() => {
    if (!entries.length) return null;
    const oldest = entries[entries.length - 1].atMs;
    const newest = Math.max(entries[0].atMs, paused ? entries[0].atMs : Date.now());
    return { start: oldest, end: Math.max(newest, oldest + 60_000) };
  }, [entries, paused]);

  const agentOptions = React.useMemo(() => {
    const seen = new Map<string, number>();
    for (const entry of entries) {
      const key = entry.frame.identity?.trim();
      if (key && key !== "_system") seen.set(key, (seen.get(key) ?? 0) + 1);
      const actor = entry.actor;
      if (actor && actor !== key && actor !== "_system") seen.set(actor, (seen.get(actor) ?? 0) + 1);
    }
    return [...seen.entries()].sort(([a], [b]) => nameOf(a).localeCompare(nameOf(b)));
  }, [entries, nameOf]);

  const activityKeys = React.useMemo(() => agentOptions.map(([key]) => key), [agentOptions]);
  const activityCounts = React.useMemo(() => new Map(agentOptions), [agentOptions]);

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

  const items = React.useMemo<ListItem[]>(() => {
    if (grouped !== "on") return rows.map((entry) => ({ kind: "row" as const, key: entry.rowKey, entry }));
    const list: ListItem[] = [];
    for (const group of groupByInteraction(rows)) {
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
  }, [rows, grouped, openGroups]);

  const rowHeight = ROW_HEIGHT[density];
  const estimate = React.useCallback((item: ListItem) =>
    item.kind === "row" && expanded.has(item.key) ? rowHeight + 320 : rowHeight, [rowHeight, expanded]);

  React.useLayoutEffect(() => {
    if (!scrolled.current || !streamRef.current) return;
    streamRef.current.scrollTop = 0;
    scrolled.current = false;
  }, [needle, agent, level, range, grouped, internal]);

  React.useEffect(() => {
    if (!target) return undefined;
    const timer = setTimeout(() => setTarget(null), 1600);
    return () => clearTimeout(timer);
  }, [target]);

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
  const openChat = (identity: string) => {
    if (navigation?.openAgent) navigation.openAgent(identity, "chat");
    else onOpenAgent?.(identity, "chat");
  };
  const canOpenChat = Boolean(navigation?.openAgent || onOpenAgent);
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

  const renderRow = (item: Extract<ListItem, { kind: "row" }>) => {
    const { entry } = item;
    const frame = entry.frame;
    const rowLevel = logLevel(entry);
    const isOpen = expanded.has(item.key);
    const identity = frame.identity?.trim() || "";
    const lineId = frame.id || item.key;
    const sentence = entrySentence(entry, nameOf);
    const duration = formatLogDuration(entry.durationMs);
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
          onClick={() => toggle(item.key)}
          aria-expanded={isOpen}
          data-testid={`log-line:${lineId}:toggle`}
        >
          <span className="logline__chevron" aria-hidden="true" />
          <span className="logline__t" title={formatAbsoluteTime(entry.atMs) || undefined}>{formatLogTime(entry.atMs)}</span>
          <span className={`logline__lvl logline__lvl--${rowLevel}`}>
            <StatusMark tone={levelTone(rowLevel)} />
            {LEVEL_WORDS[rowLevel]}
          </span>
          <span className="cc-agent logline__src" title={identity || undefined}>
            {identity && identity !== "_system" ? <AgentAvatar name={nameOf(identity)} size={18} /> : null}
            <span className="cc-agent__name">{identity && identity !== "_system" ? nameOf(identity) : "System"}</span>
          </span>
          <span className="logline__fam" title={frame.event}>{entry.familyWord}</span>
          <span className="logline__msg" title={entry.snippet ? `${sentence}: ${entry.snippet}` : sentence}>
            <span className="logline__sentence">{sentence}</span>
            {entry.snippet ? <span className="logline__snippet">{`: ${entry.snippet}`}</span> : null}
            {hasStructuredOutput(frame) ? <span className="logline__badge" title="Carries structured output">structured</span> : null}
          </span>
          <span className="logline__dur">{duration}</span>
        </button>
        {isOpen ? (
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
        ) : null}
      </div>
    );
  };

  const renderGroup = (item: Extract<ListItem, { kind: "group" }>) => {
    const { group } = item;
    const open = openGroups.has(group.key);
    const lead = group.entries[group.entries.length - 1];
    const actor = group.actor;
    const span = group.endMs - group.startMs;
    return (
      <div
        key={item.key}
        className={["logs__group", `logs__group--${group.level}`, open ? "is-open" : "", target === item.key ? "is-target" : ""].filter(Boolean).join(" ")}
        data-testid={`logs-group:${group.interactionId ?? group.key}`}
      >
        <button type="button" className="logs__group-row" aria-expanded={open} onClick={() => toggleGroup(group.key)}>
          <span className="logline__chevron" aria-hidden="true" />
          <span className="logline__t">{formatLogTime(group.endMs)}</span>
          <span className={`logline__lvl logline__lvl--${group.level}`}>
            <StatusMark tone={levelTone(group.level)} />
            {LEVEL_WORDS[group.level]}
          </span>
          <span className="cc-agent logline__src">
            {actor ? <AgentAvatar name={nameOf(actor)} size={18} /> : null}
            <span className="cc-agent__name">{actor ? nameOf(actor) : "System"}</span>
          </span>
          <span className="logs__group-words">
            {entrySentence(lead, nameOf)}
          </span>
          <span className="logs__group-meta">
            {plural(group.entries.length, "event")}
            {span >= 1000 ? ` · ${formatLogDuration(span)}` : ""}
          </span>
        </button>
      </div>
    );
  };

  const summaryFacts = [
    { key: "events", text: filtered ? `${rows.length.toLocaleString()} of ${plural(entries.length, "event")}` : plural(entries.length, "event") },
    historyFact(history.coverage, agent, nameOf),
    totals.warn ? { key: "warn", text: plural(totals.warn, "warning"), tone: "warn" as const } : null,
    totals.error ? { key: "error", text: plural(totals.error, "error"), tone: "crit" as const } : null,
    {
      key: "follow",
      text: follow ? "Live" : newWhilePaused ? `Paused, ${plural(newWhilePaused, "new event")}` : "Paused",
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
            {range ? (
              <Button
                size="sm"
                className="logs__range"
                data-testid="logs-range"
                title="Clear the time range"
                aria-label={`Clear the time range ${formatTimeRange(range)}`}
                onClick={() => setRange(null)}
              >
                <span>{formatTimeRange(range)}</span>
                <KitGlyph name="close" />
              </Button>
            ) : null}
            <Button
              size="sm"
              className="logs__follow"
              title={follow ? "Pause here while new events arrive" : "Resume following new events"}
              aria-label={follow ? "Pause live updates" : "Resume live updates"}
              onClick={() => {
                // Capture both views so showing internal events while paused
                // never pulls in anything that happened after the pause.
                setPaused(paused ? null : { frames, history: typeof source === "function" ? source(true) : source });
              }}
              data-testid="logs-follow"
            >
              <StatusMark tone={follow ? "live" : "neutral"} />
              {follow ? "Pause" : "Resume"}
              {!follow && newWhilePaused ? <span className="cc-count">{newWhilePaused} new</span> : null}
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
        afterSearch={Math.max(agentOptions.length, agents?.length ?? 0) > BACKFILL_AGENTS ? (
          <ActivityAgentPicker agents={agents} identities={activityKeys} counts={activityCounts}
            nameOf={nameOf} value={agent} mode="logs" onChange={setAgent} paused={Boolean(paused)}
            coverage={history.coverage} />
        ) : (
          <SelectField
            label="Agent"
            showLabel={false}
            variant="chip"
            className="logs__agent"
            value={agent}
            onChange={(value) => setAgent(value)}
            testId="logs-agent-filter"
            options={[
              { value: "", label: "All agents" },
              ...agentOptions.map(([key, count]) => ({ value: key, label: `${nameOf(key)} (${count})` })),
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
      <div className="logs__body">
        <div className="logs__stream" ref={streamRef}
          onScroll={event => { scrolled.current = event.currentTarget.scrollTop > 0; }}>
          {follow ? null : (
            <NewItemsPill count={newWhilePaused} onClick={() => setPaused(null)} testId="logs-new" />
          )}
          {items.length > 0 ? (
            <div className="logs__list" role="list" aria-label="Events, newest first">
              <VirtualRows items={items} estimate={estimate} density={density} scrollRef={streamRef} apiRef={apiRef}>
                {({ start, end, padTop, padBottom, measureRef }) => (
                  <>
                    <div className="logs__pad" style={{ height: padTop }} aria-hidden="true" />
                    {items.slice(start, end).map((item, index) => (
                      <div role="listitem" key={item.key} ref={measureRef(item.key)} className="logs__item" aria-posinset={start + index + 1} aria-setsize={items.length}>
                        {item.kind === "row" ? renderRow(item) : renderGroup(item)}
                      </div>
                    ))}
                    <div className="logs__pad" style={{ height: padBottom }} aria-hidden="true" />
                  </>
                )}
              </VirtualRows>
            </div>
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
