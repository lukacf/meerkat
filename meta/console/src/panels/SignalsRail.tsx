import React from "react";
import type { ConsoleFrame, ConsoleRailFilterPresetConfig } from "../types";
import { VirtualRows, type VirtualRowsApi } from "../../../packages/console-components/src/panel-kit/virtual-rows";
import { filterWords } from "./record-pages";
import { countRender } from "../lib/render-counts";
import { useActivityLedger } from "../lib/activity-ledger";
import {
  ActivityBars,
  AgentName,
  Button,
  EmptyIllustration,
  IconButton,
  KitGlyph,
  RelativeTime,
  SearchField,
  riskTierWord,
  riskTone,
  SegmentedControl,
  StatusMark,
  useConsoleNavigation,
  EMPTY_AGENT_DIRECTORY,
  type AgentDirectory,
  type Tone,
} from "../../../packages/console-components/src/panel-kit";
import {
  DEFAULT_FILTER_PRESETS,
  buildSignalGroups,
  groupMatchesPreset,
  signalNameResolver,
  type PendingApprovalLike,
  type Signal,
  type SignalGroup,
  type SignalSeverity,
  type SignalTarget,
} from "./activity/signals-model";

export { buildSignalGroupsForTest, signalNameResolver } from "./activity/signals-model";

interface SignalsRailProps {
  frames: ConsoleFrame[];
  collapsed: boolean;
  onExpand?: () => void;
  onNavigate?: () => void;
  filterPresets?: ConsoleRailFilterPresetConfig[];
  activePresetId?: string;
  emptyText?: string;
  watchedIdentities?: Set<string>;
  /** Resolves agent keys to display names ("Support Triage replied"). Without
   * it, or for agents it does not know, a key gets the console's shared
   * display title for it. */
  agentDirectory?: AgentDirectory;
  /** Approvals waiting for a decision: each is a signal with Review. */
  approvals?: readonly PendingApprovalLike[];
  onPresetChange?: (presetId: string) => void;
  /** Opens a memory signal's record (offered only with memory access). */
  onOpenMemory?: (frame: ConsoleFrame) => void;
  /** A generic openPanel callback may silently ignore a hidden destination. */
  routingOffered?: boolean;
  /** Optional frame inspector in a host that handles arbitrary events. */
  onSelect?: (frame: ConsoleFrame) => void;
  /** Fallbacks while the console provides no navigation context. */
  onOpenAgent?: (identity: string, how: "details" | "chat") => void;
  onOpenApproval?: (pendingId: string) => void;
  onOpenPanel?: (kind: string) => void;
}

const SEVERITY_TONE: Readonly<Record<SignalSeverity, Tone>> = {
  critical: "crit",
  warning: "warn",
  info: "neutral",
};

const PULSE_BINS = 15;
const estimateSignalHeight = () => 96;

// Back to latest and End can target an unmounted row. Only transfer focus
// after the measured window actually contains that row.
function SignalFocus({ restore }: { restore: () => void }) {
  React.useLayoutEffect(() => { restore(); });
  return null;
}

/** A signal's mark: its severity, or for a quiet one the good outcome or live work it reports. */
function signalTone(group: SignalGroup): Tone {
  if (group.severity !== "info") return SEVERITY_TONE[group.severity];
  const lead = group.items.find((item) => item.raw.event === "interaction_complete");
  return lead ? "ok" : "neutral";
}

/** The words of an open button: where the signal leads. */
function openLabel(target: SignalTarget): string {
  switch (target.kind) {
    case "chat": return "Open chat";
    case "agent": return "Open details";
    case "approval": return "Open approval";
    case "memory": return "Open in Memory";
    case "routing": return "Open Routing";
  }
}

/** Only this small header subscribes to the ledger. A token in the
 * activity count must not remount or reconcile the list of signals. */
function SignalPulse({ list, latest }: {
  latest: () => void;
  list: React.RefObject<HTMLDivElement | null>;
}) {
  const ledger = useActivityLedger({ tickMs: 60_000 });
  const [away, setAway] = React.useState(false);
  React.useEffect(() => {
    const node = list.current;
    if (!node) return;
    const onScroll = () => setAway(node.scrollTop > 80);
    node.addEventListener("scroll", onScroll, { passive: true });
    return () => node.removeEventListener("scroll", onScroll);
  }, [list]);
  // Ledger timestamps identify the start of each minute. Include this
  // minute even on its first millisecond, also on the keyboard readout.
  const minute = 60_000;
  const endMs = (Math.floor(ledger.nowMs / minute) + 1) * minute;
  const pulse = React.useMemo(
    () => ledger.series(null, "events", { bins: PULSE_BINS, binMs: minute, endMs }),
    [ledger, endMs],
  );
  const pulseTotal = pulse.reduce((sum, value) => sum + value, 0);

  return (
    <>
      <div className="rail__head">
        <span className="rail__title">Signals</span>
        {away ? (
          <Button size="sm" variant="ghost" className="rail__latest" onClick={latest} title="Back to latest" aria-label="Back to latest">
            <KitGlyph name="chevron" />
            <span>Back to latest</span>
          </Button>
        ) : (
          <span className="rail__sub">
            <span>{pulseTotal.toLocaleString()} {pulseTotal === 1 ? "event" : "events"}</span>{" "}
            <span>in 15m</span>
          </span>
        )}
      </div>
      <div className="rail__pulse">
        <ActivityBars
          values={pulse}
          span={PULSE_BINS * minute}
          end={endMs}
          ticks={false}
          width="auto"
          height={22}
          live={pulse[pulse.length - 1] > 0}
          label={pulseTotal
            ? `${pulseTotal.toLocaleString()} ${pulseTotal === 1 ? "event" : "events"} in the last 15 minutes, ${pulse[pulse.length - 1]} this minute`
            : "No activity in the last 15 minutes"}
          className="rail__spark"
          testId="signals-pulse"
        />
      </div>
    </>
  );
}

/// Memoised: the app root re-renders on every coalesced frame flush and on
/// each debounced draft publish, and the props here are stable references
/// (see ConsoleApp), so unchanged input skips the whole subtree.
export const SignalsRail = React.memo(function SignalsRail({
  frames,
  collapsed,
  onExpand,
  onNavigate,
  filterPresets,
  activePresetId,
  emptyText,
  watchedIdentities,
  agentDirectory = EMPTY_AGENT_DIRECTORY,
  approvals,
  onPresetChange,
  onSelect,
  onOpenMemory,
  routingOffered = true,
  onOpenAgent,
  onOpenApproval,
  onOpenPanel,
}: SignalsRailProps): React.JSX.Element {
  countRender("SignalsRail");
  const navigation = useConsoleNavigation();
  const list = React.useRef<HTMLDivElement>(null);
  const presets = React.useMemo(() => {
    const configured = (filterPresets || []).filter((preset) => preset.id && preset.label);
    return configured.length > 0 ? configured : DEFAULT_FILTER_PRESETS;
  }, [filterPresets]);
  const [filter, setFilter] = React.useState<string>(activePresetId || presets[0]?.id || "all");
  const [expandedGroups, setExpandedGroups] = React.useState<Set<string>>(() => new Set());
  const detailIdPrefix = React.useId();

  React.useEffect(() => {
    if (activePresetId && presets.some((preset) => preset.id === activePresetId)) {
      setFilter(activePresetId);
    }
  }, [activePresetId, presets]);

  const groups: SignalGroup[] = React.useMemo(
    () => collapsed ? [] : buildSignalGroups(frames, agentDirectory, { approvals }),
    [collapsed, frames, agentDirectory, approvals],
  );
  const nameOf = React.useMemo(() => signalNameResolver(agentDirectory), [agentDirectory]);

  const [query, setQuery] = React.useState("");
  const [searchFocused, setSearchFocused] = React.useState(false);
  const api = React.useRef<VirtualRowsApi>(null);
  const focusKey = React.useRef<string | null>(null);
  const matches = React.useMemo(() => filterWords(groups, query, group => [
    group.severity, group.title, group.detail, nameOf(group.agent), group.agent,
    ...group.items.map(item => [
      item.label, item.detail, item.agent, nameOf(item.agent), item.approval?.pendingId,
      item.approval?.action, item.approval?.riskTier, riskTierWord(item.approval?.riskTier),
    ].join(" ")),
  ].join(" ")), [groups, nameOf, query]);

  const activePreset = presets.find((preset) => preset.id === filter) || presets[0] || DEFAULT_FILTER_PRESETS[0];
  const counts = React.useMemo(() => new Map(presets.map((preset) => [
    preset.id,
    matches.filter(group => groupMatchesPreset(group, preset, watchedIdentities)).length,
  ])), [matches, presets, watchedIdentities]);
  const shown = React.useMemo(
    () => matches.filter(group => groupMatchesPreset(group, activePreset, watchedIdentities))
      .map(group => ({ key: group.id, group })),
    [matches, activePreset, watchedIdentities],
  );
  const fallback = presets.find(preset => counts.get(preset.id) === matches.length);
  const selectPreset = (id: string) => {
    setFilter(id);
    onPresetChange?.(id);
  };
  React.useLayoutEffect(() => {
    focusKey.current = null;
    if (list.current) list.current.scrollTop = 0;
  }, [activePreset.id, query]);

  const focusMounted = () => {
    if (!focusKey.current || !list.current) return false;
    const row = Array.from(list.current.querySelectorAll<HTMLElement>(".signal"))
      .find(node => node.dataset.virtualKey === focusKey.current);
    if (!row) return false;
    focusKey.current = null;
    const target = row.querySelector<HTMLElement>(".signal__hit") ?? row;
    target.focus({ preventScroll: true });
    target.scrollIntoView?.({ block: "nearest" });
    return true;
  };
  function focusSignal(index: number) {
    if (!shown[index]) return;
    focusKey.current = shown[index].key;
    if (index === 0 && list.current) list.current.scrollTop = 0;
    if (!focusMounted()) {
      list.current?.focus({ preventScroll: true });
      api.current?.scrollToIndex(index, index === 0 ? "start" : "center");
    }
  }
  function moveBetweenSignals(event: React.KeyboardEvent<HTMLDivElement>) {
    if (event.altKey || event.metaKey || event.ctrlKey || event.shiftKey || !shown.length) return;
    const row = (event.target as Element).closest<HTMLElement>(".signal");
    const index = Number(row?.getAttribute("aria-posinset") ?? 0) - 1;
    let next: number;
    switch (event.key) {
      case "Home": next = 0; break;
      case "End": next = shown.length - 1; break;
      case "ArrowUp": next = Math.max(0, index - 1); break;
      case "ArrowDown": next = Math.min(shown.length - 1, index + 1); break;
      default: return;
    }
    event.preventDefault();
    focusSignal(next);
  }
  const openMemory = onOpenMemory ?? onSelect;

  /** Opens where a signal leads; false when the console cannot open it. */
  const canOpen = (target: SignalTarget | undefined): boolean => {
    if (!target) return false;
    switch (target.kind) {
      case "chat":
      case "agent": return Boolean(navigation?.openAgent || onOpenAgent);
      case "approval": return Boolean(navigation?.openApproval || onOpenApproval);
      case "memory": return Boolean(openMemory);
      case "routing": return routingOffered && Boolean((target.routeKey && navigation?.openRoute) || navigation?.openPanel || onOpenPanel);
    }
  };
  const open = (target: SignalTarget | undefined): void => {
    if (!target || !canOpen(target)) return;
    onNavigate?.();
    switch (target.kind) {
      case "chat":
      case "agent": {
        const how = target.kind === "chat" ? "chat" : "details";
        if (navigation?.openAgent) navigation.openAgent(target.identity, how);
        else onOpenAgent?.(target.identity, how);
        return;
      }
      case "approval":
        if (navigation?.openApproval) navigation.openApproval(target.pendingId);
        else onOpenApproval?.(target.pendingId);
        return;
      case "memory":
        // The memory pivot stays behind the console's memory read gate.
        openMemory?.(target.frame);
        return;
      case "routing":
        if (target.routeKey && navigation?.openRoute) navigation.openRoute(target.routeKey);
        else if (navigation?.openPanel) navigation.openPanel("routing");
        else onOpenPanel?.("routing");
        return;
    }
  };

  function toggleGroup(group: SignalGroup): void {
    if (group.items.length <= 1) {
      const item = group.items[0];
      if (!canOpen(item.target)) onSelect?.(item.raw);
      else open(item.target);
      return;
    }
    setExpandedGroups((prev) => {
      const present = new Set(groups.map(item => item.id));
      const next = new Set([...prev].filter(id => present.has(id)));
      if (next.has(group.id)) next.delete(group.id);
      else next.add(group.id);
      return next;
    });
  }

  if (collapsed) {
    return (
      <aside
        className="rail rail--collapsed"
        data-collapsed="true"
        data-testid="signals-rail"
      >
        <button type="button" className="shell__expand" aria-label="Show signals" title="Expand signals rail" onClick={onExpand}>
          <i className="rail__grip" aria-hidden="true" />
        </button>
      </aside>
    );
  }

  return (
    <aside className="rail" tabIndex={-1} data-testid="signals-rail" aria-label="Signals">
      <SignalPulse list={list} latest={() => focusSignal(0)} />
      <SegmentedControl
        className="rail__filters"
        scrollable
        ariaLabel="Show signals"
        value={activePreset.id}
        onChange={selectPreset}
        options={presets.map((preset) => ({
          id: preset.id,
          label: <span className="rail__filter-label">{preset.label}</span>,
          title: preset.label,
          count: counts.get(preset.id) || 0,
          testId: `signals-filter:${preset.id}`,
        }))}
      />
      {groups.length > 10 || query || searchFocused ? (
        <SearchField
          className="rail__search" label="Search signals" testId="signals-search"
          value={query} onChange={setQuery} placeholder="Search signals"
          onFocus={() => setSearchFocused(true)}
          onBlur={() => setSearchFocused(false)}
          onKeyDown={event => {
            if (event.nativeEvent.isComposing || event.keyCode === 229) return;
            if (event.key === "Escape" && query) {
              event.preventDefault();
              event.stopPropagation();
              setQuery("");
            } else if (event.key === "ArrowDown" && shown.length) {
              event.preventDefault();
              focusSignal(0);
            }
          }}
        />
      ) : null}
      <div className="rail__list" ref={list} tabIndex={-1} onKeyDown={moveBetweenSignals}>
        <VirtualRows
          key={JSON.stringify([activePreset.id, query])}
          items={shown} estimate={estimateSignalHeight} density="signals"
          scrollRef={list} apiRef={api} initialRows={14} overscanPx={340} preserveAnchor
        >
          {({ start, end, padTop, padBottom, minHeight, measureRef }) => (
            <ol role="list" aria-label="Recent signals" style={{ minHeight }}>
              {shown.length === 0 && (
                <li className="rail__empty">
                  <EmptyIllustration name={groups.length ? "search" : "timeline"} size="inline" className="rail__empty-art" />
                  <span>{query && !matches.length ? "No signals match this search."
                    : groups.length ? `No signals match “${activePreset.label}”.` : emptyText || "No meaningful signals yet."}</span>
                  {query && !matches.length ? (
                    <Button size="sm" onClick={() => setQuery("")}>Clear search</Button>
                  ) : groups.length > 0 && fallback && (
                    <Button size="sm" onClick={() => selectPreset(fallback.id)}>{query ? "Show matches in all signals" : "Show all signals"}</Button>
                  )}
                </li>
              )}
              <li aria-hidden="true" style={{ height: padTop }} />
              {shown.slice(start, end).map(({ key, group: s }, offset) => {
                const index = start + offset;
                const expanded = expandedGroups.has(s.id);
                const detailId = `${detailIdPrefix}detail-${index}`;
                const grouped = s.items.length > 1;
                const agentKey = s.agent && s.agent !== "_system" ? s.agent : "";
                const single: Signal | undefined = grouped ? undefined : s.items[0];
                const approval = single?.approval;
                const risk = riskTierWord(approval?.riskTier);
                const target = s.target;
                const memoryPivot = Boolean(single && single.raw.event.startsWith("memory.") && openMemory);
                const actionable = grouped || canOpen(target) || Boolean(onSelect);
                const Label = actionable ? "button" : "span";
                const showOpen = canOpen(target) && target?.kind !== "memory" && !approval;
                const tone = signalTone(s);
                return (
                  <li
                    key={key}
                    ref={measureRef(key)}
                    aria-setsize={shown.length}
                    aria-posinset={index + 1}
                    className="signal cc-reveal-host"
                    data-sev={s.severity}
                    data-tone={tone}
                    data-testid={`signal:${s.id}`}
                    data-expanded={expanded ? "true" : "false"}
                    data-static={!actionable || undefined}
                    onClick={(event) => {
                      if (!actionable) return;
                      // The label button and the row's other controls handle their
                      // own clicks; anywhere else on the row opens it.
                      const clicked = event.target as Element | null;
                      if (clicked?.closest?.("a, button, input, select, textarea, summary")) return;
                      toggleGroup(s);
                    }}
                  >
                    <span className="signal__bar" />
                    <span className="signal__body">
                      <span className="signal__head">
                        <StatusMark tone={tone} className="signal__mark" />
                        {/* The label is the row's button; the Memory pivot, Review
                            and the grouped events sit beside it, never inside. */}
                        <Label
                          type={actionable ? "button" : undefined}
                          className="signal__hit"
                          tabIndex={actionable ? undefined : -1}
                          aria-expanded={grouped ? expanded : undefined}
                          aria-describedby={detailId}
                          onClick={actionable ? () => toggleGroup(s) : undefined}
                        >
                          <span className="signal__label">
                            {grouped && <span className="signal__chevron" aria-hidden="true" />}
                            {s.title}
                            {grouped && <span className="signal__count">{s.items.length}</span>}
                          </span>
                        </Label>
                        {s.atMs ? <RelativeTime value={s.atMs} className="signal__time" /> : null}
                      </span>
                      <span className="signal__detail" id={detailId} title={s.detail}>
                        {risk && (
                          <span className="signal__risk" data-tone={riskTone(approval?.riskTier)}>
                            {`${risk} risk · `}
                          </span>
                        )}
                        {s.detail}
                        <span className="cc-visually-hidden">{` · ${nameOf(s.agent)}`}</span>
                      </span>
                      <span className="signal__foot">
                        {agentKey ? (
                          <AgentName id={agentKey} avatar={18} link onNavigate={onNavigate} directory={agentDirectory} className="signal__agent" />
                        ) : (
                          <span className="signal__agent cc-agent"><span className="cc-agent__name">{nameOf(s.agent)}</span></span>
                        )}
                        <span className="signal__actions">
                          {approval && canOpen(target) ? (
                            <Button
                              size="sm"
                              className="signal__review"
                              aria-describedby={detailId}
                              data-testid={`signal-review:${approval.pendingId}`}
                              onClick={(event) => {
                                event.stopPropagation();
                                open(target);
                              }}
                            >
                              Review
                            </Button>
                          ) : null}
                          {memoryPivot ? (
                            <button
                              type="button"
                              className="signal__memory-pivot"
                              data-testid="signal-memory-pivot"
                              onClick={(event) => {
                                event.stopPropagation();
                                onNavigate?.();
                                openMemory?.(s.items[0].raw);
                              }}
                            >
                              Open in Memory
                            </button>
                          ) : null}
                          {showOpen && target ? (
                            <IconButton
                              reveal
                              quiet
                              size="sm"
                              glyph="arrow-right"
                              label={openLabel(target)}
                              className="signal__open"
                              data-testid={`signal-open:${s.id}`}
                              onClick={(event) => {
                                event.stopPropagation();
                                open(target);
                              }}
                            />
                          ) : null}
                        </span>
                      </span>
                      {s.items.length > 1 && expanded && (
                        <span className="signal__events">
                          {s.items.map((item) => {
                            const content = <>
                              <span className="signal__event-label">{item.label}</span>
                              <span className="signal__event-detail">{item.detail}</span>
                            </>;
                            if (!canOpen(item.target) && !onSelect) {
                              return <span key={item.id} className="signal__event">{content}</span>;
                            }
                            return (
                              <button
                                key={item.id}
                                className="signal__event"
                                type="button"
                                onClick={(event) => {
                                  event.stopPropagation();
                                  if (canOpen(item.target)) open(item.target);
                                  else onSelect?.(item.raw);
                                }}
                              >{content}</button>
                            );
                          })}
                        </span>
                      )}
                    </span>
                  </li>
                );
              })}
              <li aria-hidden="true" style={{ height: padBottom }} />
              <SignalFocus restore={focusMounted} />
            </ol>
          )}
        </VirtualRows>
      </div>
    </aside>
  );
});
