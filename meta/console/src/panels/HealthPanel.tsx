import { compareDisplayNames } from "../../../packages/console-core/src/display-order";
import React from "react";
import type { IdentityStatusRow, UnobservedFacts } from "@console-core";
import {
  AgentAvatar,
  Button,
  Chip,
  EmptyState,
  EntityCard,
  FigureTile,
  FilterBar,
  GlanceStrip,
  HeatStrip,
  KeyValueList,
  PanelBody,
  PanelHeader,
  PanelSection,
  PanelShell,
  StatusPill,
  humanizeEnum,
  plural,
  standardPanelMenu,
  useAgentDirectory,
  usePanelDensity,
  useShowTechnicalIds,
  type SummaryFact,
  type Tone,
} from "../../../packages/console-components/src/panel-kit";
import { heatLevels } from "../../../packages/console-components/src/viz/charts/heat-strip";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import { RangePager, pageRange } from "../../../packages/console-components/src/panel-kit/page-controls";
import { identityDisplayTitle } from "../../../packages/console-core/src/agent-title";
import { reachabilityWords } from "./AgentDetailsPanel";
import type { ConsoleAgent } from "../types";
import { agentHealth, type AgentHealth, type AgentHealthKind } from "../lib/agent-status";
import { useActivityLedger } from "../lib/activity-ledger";
import { HOUR_MS, agentLiveActivity, healthReason, hourCeiling, hourLabel, hourlyActivity, seriesWords, type AgentLiveActivity } from "../lib/agent-activity";
import { useMeasuredWidth } from "../lib/use-element-width";

/** The team facts Health reads besides its agents (`health_overview.live_snapshot`). */
export interface HealthTeamSnapshot {
  /** Whether the team runs; null when nothing observed it. */
  running?: boolean | null;
  loadedModules?: unknown[];
  loadedModuleCount?: number;
  unobserved?: UnobservedFacts;
}

/** The order tiles take: the worst first. */
const KIND_ORDER: Readonly<Record<AgentHealthKind, number>> = {
  broken: 0,
  stalled: 1,
  needs_repair: 2,
  degraded: 3,
  unobserved: 4,
  working: 5,
  healthy: 6,
  retiring: 7,
  retired: 8,
};

/** Bound both cards and the 24-hour chart (including its table twin). */
const PAGE_SIZE = 24;
/** Room for the agents' names at the left of the activity grid. */
const HEAT_LABEL_WIDTH = 140;

type HealthFilter = "healthy" | "working" | "degraded" | "stalled" | "repair";

const FILTER_KINDS: Readonly<Record<HealthFilter, readonly AgentHealthKind[]>> = {
  healthy: ["healthy"],
  working: ["working"],
  degraded: ["degraded"],
  stalled: ["stalled", "broken"],
  repair: ["needs_repair"],
};

interface HealthEntry {
  row: IdentityStatusRow;
  identity: string;
  name: string;
  health: AgentHealth;
  activityKey: string;
  reason: string;
}

/** The status fields of a health row, with the member state the console
 * shows (the repair hold reads "needs repair") and, from the roster, the
 * response phase that says a busy agent is working. */
function healthOf(row: IdentityStatusRow, label: string, agent: ConsoleAgent | undefined, activity: AgentLiveActivity): AgentHealth {
  const state = label.trim().toLowerCase() === "needs repair" ? "needs_repair" : label;
  return agentHealth(
    {
      state,
      response_phase: agent?.response_phase,
      progress: row.progress ?? agent?.progress,
      labels: row.labels,
      unobserved: row.unobserved ?? agent?.unobserved,
    },
    { openRun: activity.openRun },
  );
}

/** A tile's second line: the role, and the reachability only where it is
 * not the usual "Can receive messages". */
function tileSubtitle(row: IdentityStatusRow): string {
  const role = row.role ? humanizeEnum(row.role) : "";
  const reach = row.addressability === "addressable" ? "" : reachabilityWords(row.addressability);
  return [role, reach].filter(Boolean).join(" · ");
}

/** "router · delivery": the loaded modules' names in words. */
function moduleNames(modules: unknown[] | undefined): string[] {
  return (modules || [])
    .map((module) => {
      if (typeof module === "string") return module;
      if (module && typeof module === "object") {
        const record = module as Record<string, unknown>;
        const name = record.name ?? record.id ?? record.module;
        return typeof name === "string" ? name : "";
      }
      return "";
    })
    .filter(Boolean);
}

function teamFact(team: HealthTeamSnapshot | null | undefined): SummaryFact | null {
  if (!team) return null;
  if (team.running === true) return { key: "team", text: "team running", tone: "ok", testId: "health-summary:team" };
  if (team.running === false) return { key: "team", text: "team stopped", tone: "warn", testId: "health-summary:team" };
  if (team.running === null) return { key: "team", text: "team not observed", tone: "locked", testId: "health-summary:team" };
  return null;
}

function HealthUnavailable({ onRetry }: { onRetry?: () => Promise<unknown> }) {
  const [state, setState] = React.useState<"idle" | "pending" | "failed">("idle");
  const retry = async () => {
    if (!onRetry || state === "pending") return;
    setState("pending");
    try {
      await onRetry();
      setState("idle");
    } catch {
      setState("failed");
    }
  };
  return (
    <EmptyState
      kind={state === "failed" ? "error" : "unavailable"}
      role="status"
      title="Agent health is unavailable"
      body={state === "failed" ? "Couldn’t refresh health. Check your connection and try again." : "The latest update didn’t include agent health."}
      action={onRetry && <Button size="sm" onClick={retry} disabled={state === "pending"}>{state === "pending" ? "Retrying…" : "Retry"}</Button>}
    />
  );
}

/**
 * Health (console v2 spec B11): is every agent healthy, and if not, which
 * and since when. A glance strip of counts by health, one tile per agent
 * (the worst first: its status in words, why, a day's activity), the team's
 * activity by hour, and the team's own state and modules. A tile opens the
 * agent's details beside Health.
 */
export function HealthPanel({
  identities,
  onRetry,
  stateLabel,
  onOpen,
  canOpen,
  agents,
  team,
  now,
}: {
  /** A missing list is an unavailable observation. An empty list is a real count. */
  identities: IdentityStatusRow[] | undefined;
  onRetry?: () => Promise<unknown>;
  stateLabel: (row: IdentityStatusRow) => string;
  onOpen?: (identity: string) => void;
  /** Whether a row's agent has details to open; rows that cannot open are
   * not buttons. */
  canOpen?: (identity: string) => boolean;
  /** The roster's agents: their response phase tells a busy agent apart. */
  agents?: ConsoleAgent[];
  team?: HealthTeamSnapshot | null;
  /** A fixed clock (tests, the gallery). */
  now?: () => number;
}): React.JSX.Element {
  const directory = useAgentDirectory();
  const rows = team?.unobserved?.fields.includes("identities") ? undefined : identities;
  const ledger = useActivityLedger({ tickMs: 30_000, paused: !rows?.length });
  const nowMs = now ? now() : ledger.nowMs;
  const [density, setDensity] = usePanelDensity("health");
  const [showIds, setShowIds] = useShowTechnicalIds("health");
  const [filter, setFilter] = React.useState<HealthFilter | null>(null);
  const [query, setQuery] = React.useState("");
  const [view, setView] = React.useState<"cards" | "hourly">("cards");
  const [page, setPage] = React.useState(0);
  const bodyRef = React.useRef<HTMLDivElement>(null);

  // Named the way every other surface names the agent; the identity is the tooltip.
  const titleOf = (row: IdentityStatusRow) => {
    const known = directory.lookup(row.identity)?.label;
    if (known) return known;
    const displayName = (row.display_name || "").trim();
    return displayName && displayName !== row.identity
      ? displayName
      : identityDisplayTitle(row.identity, directory.nestedMobIds, { role: row.role });
  };

  const entries = React.useMemo(() => {
    if (!rows?.length) return [];
    const byKey = new Map<string, ConsoleAgent>();
    for (const agent of agents || []) {
      for (const key of [agent.identity, agent.member_id, agent.agent_id]) if (key) byKey.set(key, agent);
    }
    return rows
      .map((row): HealthEntry => {
        const agent = byKey.get(row.identity);
        const activity = agentLiveActivity(ledger, {
          identity: row.identity,
          member_id: agent?.member_id || row.identity,
          agent_id: agent?.agent_id || row.identity,
          last_activity_ms: row.last_activity_ms ?? agent?.last_activity_ms,
          progress: row.progress ?? agent?.progress,
        });
        const health = healthOf(row, stateLabel(row), agent, activity);
        const progress = row.progress ?? agent?.progress;
        return {
          row,
          identity: row.identity,
          name: titleOf(row),
          health,
          activityKey: activity.key,
          reason: healthReason(health, {
            progress,
            unobserved: row.unobserved,
            lastActivityMs: activity.lastActivityMs,
            workingSinceMs: activity.live.openTool?.startMs ?? activity.live.openRun?.startMs ?? null,
            nowMs,
          }),
        };
      })
      .sort((left, right) => KIND_ORDER[left.health.kind] - KIND_ORDER[right.health.kind] || compareDisplayNames(left.name, right.name));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [rows, agents, ledger, nowMs, directory, stateLabel]);

  const counts = React.useMemo(() => {
    const totals: Record<AgentHealthKind, number> = {
      healthy: 0, working: 0, degraded: 0, stalled: 0, broken: 0, needs_repair: 0, unobserved: 0, retired: 0, retiring: 0,
    };
    for (const entry of entries) totals[entry.health.kind]++;
    return totals;
  }, [entries]);
  const { healthy, working, degraded, stalled, broken, needs_repair: repair, unobserved } = counts;
  const members = entries.length - counts.retired - counts.retiring;
  const modules = moduleNames(team?.loadedModules);
  const moduleCount = team?.loadedModuleCount ?? (team?.loadedModules ? modules.length : undefined);

  const summary: Array<SummaryFact | null> = [
    rows ? { key: "agents", text: plural(entries.length, "agent"), testId: "health-summary:agents" } : null,
    healthy ? { key: "healthy", text: `${healthy} healthy`, testId: "health-summary:healthy" } : null,
    working ? { key: "working", text: `${working} working`, tone: "live", testId: "health-summary:working" } : null,
    degraded ? { key: "degraded", text: `${degraded} degraded`, tone: "warn", testId: "health-summary:degraded" } : null,
    stalled ? { key: "stalled", text: `${stalled} stalled`, tone: "crit", testId: "health-summary:stalled" } : null,
    broken ? { key: "broken", text: `${broken} broken`, tone: "crit", testId: "health-summary:broken" } : null,
    repair ? { key: "repair", text: `${repair} need${repair === 1 ? "s" : ""} repair`, tone: "warn", testId: "health-summary:repair" } : null,
    unobserved ? { key: "unobserved", text: `${unobserved} not observed`, tone: "locked", testId: "health-summary:unobserved" } : null,
    teamFact(team),
    moduleCount !== undefined ? { key: "modules", text: plural(moduleCount, "module"), testId: "health-summary:modules", announce: false } : null,
  ];

  const large = entries.length > PAGE_SIZE;
  const hourly = view === "hourly";
  const canSearch = entries.length > 8 || Boolean(query);
  const filtered = React.useMemo(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return entries.filter(entry => {
      if (filter && !FILTER_KINDS[filter].includes(entry.health.kind)) return false;
      if (!words.length) return true;
      const text = [entry.name, entry.identity, entry.row.role, entry.health.word, entry.reason].join(" ").toLowerCase();
      return words.every(word => text.includes(word));
    });
  }, [entries, filter, query]);
  const range = pageRange(filtered.length, PAGE_SIZE, page);
  // A new query, view or status starts at the first results. A refresh
  // with fewer rows clamps the page without resetting a reader mid-page.
  React.useLayoutEffect(() => {
    if (page !== range.index) setPage(range.index);
    if (bodyRef.current) bodyRef.current.scrollTop = 0;
  }, [filter, query, view, page, range.index]);

  const [heatRef, heatWidth] = useMeasuredWidth<HTMLDivElement>();
  const heatCell = heatWidth > 0
    ? Math.max(12, Math.min(20, Math.floor((heatWidth - HEAT_LABEL_WIDTH) / 24) - 3))
    : 12;
  const endMs = hourCeiling(nowMs);
  // Only the hourly view ranks and scales across pages. Card trends
  // read just the visible agents, including the small team's shared chart.
  const start = hourly ? 0 : range.start;
  const end = hourly ? filtered.length : range.end;
  const tiles = React.useMemo(() => filtered.slice(start, end).map(entry => ({
    entry, values: hourlyActivity(ledger, entry.activityKey, "events", endMs),
  })), [filtered, start, end, ledger, endMs]);
  const scale = React.useMemo(() => hourly ? heatLevels(tiles.flatMap(tile => tile.values)) : undefined, [tiles, hourly]);
  const ranked = React.useMemo(() => {
    if (large && !hourly) return null;
    return tiles
      .map(tile => ({ ...tile, total: tile.values.reduce((sum, value) => sum + value, 0) }))
      .sort((left, right) => right.total - left.total || compareDisplayNames(left.entry.name, right.entry.name));
  }, [tiles, large, hourly]);
  const heat = React.useMemo(() => {
    if (!ranked) return null;
    return {
      rows: ranked.slice(range.start, range.end).map(({ entry, values }) => ({
        key: entry.identity, label: entry.name, values,
        onOpen: hourly && onOpen && (!canOpen || canOpen(entry.identity)) ? () => onOpen(entry.identity) : undefined,
      })),
      busiest: ranked[range.start],
    };
  }, [ranked, hourly, range.start, range.end, onOpen, canOpen]);
  const heatColumns = React.useMemo(
    () => Array.from({ length: 24 }, (_, index) => hourLabel(endMs - (24 - index) * HOUR_MS)),
    [endMs],
  );

  const clear = () => { setPage(0); setFilter(null); setQuery(""); };
  const toggle = (next: HealthFilter) => {
    setPage(0);
    setFilter(current => current === next ? null : next);
  };
  const figure = (key: HealthFilter, label: string, value: number, tone: Tone | undefined, foot?: React.ReactNode) => (
    <FigureTile
      label={label}
      value={value}
      tone={value ? tone : undefined}
      foot={foot}
      onActivate={() => toggle(key)}
      pressed={filter === key}
      title={`Show only the ${label.toLowerCase()} agents`}
      testId={`health-glance:${key}`}
    />
  );

  const menuItems = standardPanelMenu({
    density,
    onDensityChange: setDensity,
    showTechnicalIds: showIds,
    onShowTechnicalIdsChange: setShowIds,
    getCopyData: rows ? () => ({
      team: team ?? null,
      agents: entries.map((entry) => ({ identity: entry.identity, name: entry.name, health: entry.health.kind, reason: entry.reason })),
    }) : undefined,
    testIdPrefix: "health",
  });

  const pager = <RangePager range={range} label="agents" onChange={setPage} />;
  const sectionName = filter ? `${humanizeEnum(filter === "repair" ? "needs repair" : filter)} agents` : "Agents";
  return (
    <PanelShell className="health" testId="health-panel" density={density} showTechnicalIds={showIds}>
      <PanelHeader
        title="Health"
        summary={summary}
        summaryTestId="health-summary"
        view={large || (hourly && entries.length > 0) ? {
          ariaLabel: "Health view",
          value: view,
          onChange: (next: "cards" | "hourly") => { setPage(0); setView(next); },
          testId: "health-view",
          options: [
            { id: "cards", label: "Cards", glyph: "clusters", testId: "health-view:cards" },
            { id: "hourly", label: "By hour", glyph: "clock", testId: "health-view:hourly" },
          ],
        } : undefined}
        menu={{ label: "More actions for Health", items: menuItems, triggerTestId: "health-menu" }}
      />
      {entries.length ? (
        <GlanceStrip ariaLabel="Health at a glance" testId="health-glance">
          {figure("healthy", "Healthy", healthy, "ok", members ? `of ${plural(members, "agent")}` : undefined)}
          {figure("working", "Working", working, "live", working ? "checked when idle" : undefined)}
          {figure("degraded", "Degraded", degraded, "warn")}
          {figure("stalled", "Stalled", stalled + broken, "crit", broken ? `${broken} broken` : undefined)}
          {figure("repair", "Needs repair", repair, "warn")}
        </GlanceStrip>
      ) : null}
      {entries.length > 0 && (canSearch || filter) && (
        <FilterBar
          ariaLabel="Health filters"
          className="health__filters"
          search={canSearch ? {
            label: "Search health", placeholder: "Search agents, roles or status", value: query,
            onChange: value => { setPage(0); setQuery(value); }, testId: "health-search",
          } : undefined}
          modified={Boolean(query || filter)}
          onClear={clear}
          clearTestId="health-clear"
        >
          {filter && hourly && <span className="health__filter">{sectionName}</span>}
        </FilterBar>
      )}
      <PanelBody className="health__body" scrollRef={bodyRef}>
        {!rows ? (
          <HealthUnavailable onRetry={onRetry} />
        ) : entries.length === 0 ? (
          <EmptyState
            illustration="agents"
            title="No agents to report on yet"
            body="Health appears here once a team is running: each agent's status, why, and since when."
          />
        ) : (
          <>
            {(!hourly || !filtered.length) && <PanelSection
              label={sectionName}
              count={range.total < 2 ? filtered.length : undefined}
              action={pager}
              headerAs="div"
              padded
              testId="health-tiles"
            >
              {tiles.length === 0 ? (
                <EmptyState
                  inline kind="filtered"
                  title={query.trim() ? "No matching agents" : "No agents in this state right now."}
                  action={<Button size="sm" onClick={clear}>Clear filters</Button>}
                />
              ) : (
                <ul className="health__tiles">
                  {tiles.map(({ entry, values }) => {
                    const openable = Boolean(onOpen) && (canOpen ? canOpen(entry.identity) : true);
                    const unobservedReason = entry.health.kind === "unobserved" && entry.row.unobserved?.reason;
                    return (
                      <li key={entry.identity} className="health__cell" data-testid={`health-tile:${entry.identity}`} data-health={entry.health.kind}>
                        <EntityCard
                          kind="agent"
                          testId={`health-identity:${entry.identity}`}
                          className="health__tile"
                          dataAttributes={{ "data-health": entry.health.kind, "data-tone": entry.health.tone }}
                          mark={<AgentAvatar name={entry.name} size={22} live={entry.health.kind === "working"} />}
                          title={<span title={entry.identity}><NumberedName>{entry.name}</NumberedName></span>}
                          activateLabel={openable ? `${entry.name}, ${entry.health.word}` : undefined}
                          subtitle={tileSubtitle(entry.row) || undefined}
                          status={<StatusPill tone={entry.health.tone}>{entry.health.word}</StatusPill>}
                          now={{ text: unobservedReason ? `Not observed: ${String(unobservedReason).replace(/_/g, " ")}` : entry.reason, live: entry.health.kind === "working" }}
                          trend={{
                            values,
                            label: seriesWords(values, endMs, "event"),
                            live: entry.health.kind === "working",
                            kind: "bars",
                          }}
                          technical={showIds ? [{ label: "Identity", value: entry.identity }] : undefined}
                          live={entry.health.kind === "working"}
                          onActivate={openable ? () => onOpen?.(entry.identity) : undefined}
                        />
                      </li>
                    );
                  })}
                </ul>
              )}
            </PanelSection>}
            {heat && heat.rows.length > 0 && <PanelSection
              label={range.total > 1 ? "Last 24 hours" : "Activity by hour"}
              action={range.total > 1 ? pager : <span className="health__heat-note">Last 24 hours</span>}
              headerAs="div"
              padded
              testId="health-activity"
            >
              <div ref={heatRef} className="health__heat-measure" aria-hidden="true" />
              <HeatStrip
                rows={heat.rows}
                scale={scale}
                columns={heatColumns}
                rowLabelWidth={HEAT_LABEL_WIDTH}
                cell={heatCell}
                gap={heatCell >= 12 ? 3 : 2}
                columnTick={(index) => (index % 3 === 0 ? heatColumns[index].slice(0, 2) : null)}
                label={heat.busiest && heat.busiest.total > 0
                  ? `Events per agent per hour over the last 24 hours. Busiest on this page is ${heat.busiest.entry.name} with ${heat.busiest.total}.`
                  : "No activity recorded for these agents in the last 24 hours"}
                formatCell={(row, column, value) => `${row.label} · ${heatColumns[column]} · ${plural(value, "event")}`}
                testId="health-heat"
              />
              {!heat.busiest?.total && <p className="health__note">No activity recorded for these agents in the last 24 hours.</p>}
            </PanelSection>}
            <PanelSection label="Team" headerAs="div" padded testId="health-team">
              <KeyValueList
                items={[
                  { label: "Team", value: team?.running === true ? "Running" : team?.running === false ? "Stopped" : "Not observed" },
                  {
                    label: "Modules",
                    value: modules.length ? (
                      <span className="cc-chips health__modules">
                        {modules.map((name) => (
                          <Chip key={name} variant="quiet" className="health__module">{name}</Chip>
                        ))}
                      </span>
                    ) : moduleCount ? plural(moduleCount, "module") : "None loaded",
                  },
                ]}
              />
            </PanelSection>
          </>
        )}
      </PanelBody>
    </PanelShell>
  );
}
