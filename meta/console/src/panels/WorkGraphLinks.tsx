import { compareDisplayNames } from "../../../packages/console-core/src/display-order";
import React from "react";
import { AgentAvatar, Button, IconButton, KitGlyph, SegmentedControl, SelectField, plural, useAgentDirectory } from "../../../packages/console-components/src/panel-kit";
import { PageControls, RangePager, pageRange } from "../../../packages/console-components/src/panel-kit/page-controls";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import { SearchPicker } from "../../../packages/console-components/src/panel-kit/search-picker";
import { workGraphHolderOf } from "../lib/workgraph-filter";
import { workGraphEdgeWord } from "../lib/workgraph-layout";
import type { WorkGraphModel, WorkGraphModelItem, WorkGraphModelLink } from "../lib/workgraph-layout";
import type { ImpactGroup } from "../lib/workgraph-overview";
import { groupImpactLinks, impactEndpoints, indexWorkGraphLinks, workGraphImpact, workState, workStateLabel } from "../lib/workgraph-overview";

type LinksProps = {
  filterKey?: string;
  model: WorkGraphModel;
  links: readonly WorkGraphModelLink[];
  critical: ReadonlySet<string>;
  highlightCriticalPath: boolean;
  card: (item: WorkGraphModelItem) => React.ReactNode;
  initialId?: string;
  hidden?: boolean;
  reveal?: { id: string } | null;
};

const MODES = [{ id: "trace", label: "Trace" }, { id: "list", label: "List" }] as const;
const WITH_IMPACT = [MODES[0], { id: "impact", label: "Impact", title: "Rank blockers by dependent work" }, MODES[1]] as const;
const BRANCH_SIZE = 3;

function isDirected(link: WorkGraphModelLink) {
  return link.relation === "blocks" || link.kind === "supersedes" || link.kind === "derived_from";
}

function JumpNumber({ value, max, label, onChange }: {
  value: number; max: number; label: string; onChange: (value: number) => void;
}) {
  const [draft, setDraft] = React.useState<string | null>(null);
  const commit = (input: HTMLInputElement) => {
    const next = input.valueAsNumber;
    if (Number.isInteger(next) && next >= 1 && next <= max && next !== value) onChange(next);
    setDraft(null);
  };
  return (
    <input type="number" inputMode="numeric" min="1" max={max} aria-label={label} value={draft ?? value}
      onFocus={event => event.currentTarget.select()}
      onChange={event => setDraft(event.currentTarget.value)}
      onBlur={event => commit(event.currentTarget)}
      onKeyDown={event => {
        if (event.key === "Escape" || event.key === "Enter") {
          event.stopPropagation();
          event.preventDefault();
          if (event.key === "Escape") setDraft(null);
          else commit(event.currentTarget);
          event.currentTarget.select();
        }
      }} />
  );
}

/** A dense graph may have thousands of ranges. Keep random access without
 * making the browser lay out a select option for each range. */
function LinkPages({ range, label, onChange }: {
  range: ReturnType<typeof pageRange>;
  label: string;
  onChange: (page: number) => void;
}) {
  if (range.total < 2) return null;
  if (range.size === 1 && range.total <= 6) return (
    <PageControls index={range.index} total={range.total} label={label} onChange={onChange}>
      {range.index + 1} of {range.total}
    </PageControls>
  );
  if (range.total <= 60) return <RangePager range={range} label={label} onChange={onChange} />;
  return (
    <PageControls index={range.index} total={range.total} label={label} onChange={onChange}>
      <span className="work-links__jump">
        <span className="work-links__page-label">Page</span>
        <JumpNumber value={range.index + 1} max={range.total} label={`Page of ${label}`} onChange={value => onChange(value - 1)} />
        of {range.total.toLocaleString()}
      </span>
    </PageControls>
  );
}

function Arrow({ directed }: { directed: boolean }) {
  return (
    <svg className="work-links__tip" width="8" height="12" viewBox="0 0 8 12" aria-hidden="true">
      {directed ? <path d="M1 1L6 6L1 11" fill="none" stroke="currentColor" strokeWidth="1.6" />
        : <circle cx="5" cy="6" r="2.5" fill="currentColor" />}
    </svg>
  );
}

type ImpactOrder = "downstream" | "direct" | "sole";
type ImpactView = { order: ImpactOrder; page: number };

const IMPACT_METRICS = [
  { value: "downstream", label: "Downstream", hint: "Open items that depend on this work, counted once each." },
  { value: "direct", label: "Direct", hint: "Open items with a direct dependency." },
  { value: "sole", label: "Only blocker", hint: "Direct dependents with no other known blocker." },
] as const;

type GroupView = {
  by: ImpactGroup;
  filter?: string;
  page: number;
  pair?: string;
  linkPage?: number;
};

type ImpactProps = LinksProps & {
  view: ImpactView;
  change: (view: ImpactView) => void;
  trace: (id: string) => void;
  restore: React.MutableRefObject<string | null>;
};

function Impact(props: ImpactProps & { group: GroupView | null; setGroup: (group: GroupView | null) => void }) {
  const { model, links, group, setGroup } = props;
  const directory = useAgentDirectory();
  const index = React.useMemo(() => impactEndpoints(model, links, directory), [model, links, directory]);
  const grouping = group && index[group.by] ? group : null;
  const options: { id: ImpactGroup | "item"; label: string }[] = [{ id: "item", label: "Items" }];
  if (index.holder) options.push({ id: "holder", label: "Holders" });
  if (index.goal) options.push({ id: "goal", label: "Goals" });
  return (
    <div className="work-impact" data-testid="workgraph-impact">
      {options.length > 1 ? (
        <SegmentedControl options={options} value={grouping?.by ?? "item"} ariaLabel="Group blockers by"
          onChange={by => setGroup(by === "item" ? null : { by, page: 0 })} />
      ) : null}
      {grouping ? (
        <ImpactPairs {...props} key={grouping.by} group={grouping} index={index} changeGroup={setGroup} />
      ) : <ImpactRows {...props} />}
    </div>
  );
}

function ImpactPairs(props: LinksProps & {
  group: GroupView;
  restore: React.MutableRefObject<string | null>;
  index: ReturnType<typeof impactEndpoints>;
  changeGroup: (group: GroupView) => void;
}) {
  const { group, index, changeGroup, critical, highlightCriticalPath, restore } = props;
  const { by, filter, page } = group;
  const { rows, groups } = React.useMemo(() => groupImpactLinks(index, by), [index, by]);
  const selected = filter === undefined ? undefined : groups.get(filter);
  const filtered = React.useMemo(() => selected
    ? rows.filter(row => row.from.id === selected.key || row.to.id === selected.key) : rows, [rows, selected]);
  const pair = React.useMemo(() => group.pair ? filtered.find(row => row.key === group.pair) : null, [filtered, group.pair]);
  const range = pageRange(filtered.length, 6, page);
  const maximum = rows[0]?.waiting ?? 1;
  const root = React.useRef<HTMLDivElement>(null);
  const focus = React.useRef<string | null>(null);
  React.useLayoutEffect(() => {
    if (!focus.current && !restore.current) return;
    const buttons = root.current?.querySelectorAll<HTMLButtonElement>("[data-pair]");
    const button = Array.from(buttons ?? []).find(el => el.dataset.pair === focus.current)
      ?? root.current?.querySelector<HTMLButtonElement>("button");
    button?.focus({ preventScroll: true });
    button?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    focus.current = null;
    restore.current = null;
  }, [pair, restore]);
  const back = () => {
    focus.current = group.pair ?? null;
    changeGroup({ by, filter, page });
  };
  const names = by === "holder" ? "holders" : "goals";
  const caption = (id: string) => {
    const entry = groups.get(id)!;
    return entry.detail ? entry.label + " · " + entry.detail : entry.label;
  };
  if (pair) return (
    <div className="work-impact__detail" ref={root} onKeyDown={event => {
      if (event.key !== "Escape" || event.defaultPrevented || event.nativeEvent.isComposing
        || event.target instanceof HTMLSelectElement || event.target instanceof HTMLInputElement) return;
      event.stopPropagation();
      event.preventDefault();
      back();
    }}>
      <div className="work-impact__tools">
        <button type="button" className="work-map__back" onClick={back}>
          <KitGlyph name="arrow-right" /> Back to {names}
        </button>
        <strong>{plural(pair.links.length, "link")}</strong>
      </div>
      <p className="work-impact__hint">{caption(pair.from.id)} → {caption(pair.to.id)}</p>
      <LinkList {...props} links={pair.links} page={group.linkPage ?? 0}
        setPage={linkPage => changeGroup({ ...group, linkPage })} />
    </div>
  );

  const side = (id: string, count: number, waiting: boolean) => (
    <span className="work-flow__party">
      <span className="work-map__name">
        {by === "holder" ? <AgentAvatar name={groups.get(id)!.label} /> : <KitGlyph name="flag" />}
        <span className="work-map__title"><NumberedName>{caption(id)}</NumberedName></span>
      </span>
      <span className="work-map__summary">{waiting ? count.toLocaleString() + " waiting" : plural(count, "blocker")}</span>
    </span>
  );
  return (
    <div ref={root} className="work-impact__pairs">
      <div className="work-impact__tools">
        <SearchPicker noun={by} label={`Filter dependencies by ${by}`}
          className="work-impact__find" testId="workgraph-impact-filter"
          caption={selected ? caption(selected.key) : "All " + names}
          reset={{ key: "", label: "All " + names }}
          value={selected ? ":" + selected.key : ""}
          choices={() => Array.from(groups.values()).sort((a, b) => b.count - a.count || compareDisplayNames(a.label, b.label))
            .map(entry => ({ ...entry, key: ":" + entry.key, search: (entry.label + " " + entry.key).toLowerCase() }))}
          onChange={value => changeGroup({ by, filter: value ? value.slice(1) : undefined, page: 0 })} />
        <LinkPages range={range} label={`${by} pairs`} onChange={page => changeGroup({ by, filter, page })} />
      </div>
      <p className="work-impact__hint">Direct dependencies between {names}, ranked by items waiting. Select a row to see the work.</p>
      {filtered.slice(range.start, range.end).map(row => {
        const label = `${caption(row.from.id)}, ${plural(row.blockers, "blocker")} → ${caption(row.to.id)}, ${row.waiting} waiting`;
        const path = highlightCriticalPath && row.links.some(link => critical.has(link.id));
        return (
          <button key={row.key} className="work-map__card work-flow" type="button" data-pair={row.key}
            title={label} aria-label={`Show ${plural(row.links.length, "link")} from ${caption(row.from.id)} to ${caption(row.to.id)}, ${plural(row.blockers, "blocker")}, ${row.waiting} waiting`}
            onClick={() => {
              focus.current = "back";
              changeGroup({ ...group, pair: row.key });
            }}>
            {side(row.from.id, row.blockers, false)}
            <span className="work-flow__link" data-critical={path || undefined}>
              <span>{plural(row.links.length, "link")}</span>
              <span className="work-flow__arrow" style={{ height: 1 + 4 * (row.waiting - 1) / Math.max(1, maximum - 1) }} />
            </span>
            {side(row.to.id, row.waiting, true)}
            <KitGlyph name="chevron" />
          </button>
        );
      })}
    </div>
  );
}

function ImpactRows({ model, links, card, view, change, trace, restore }: ImpactProps) {
  const { order, page } = view;
  const counts = React.useMemo(() => workGraphImpact(model, links), [model, links]);
  const rows = React.useMemo(() => [...counts].sort((a, b) => b[order] - a[order] ||
    b.downstream - a.downstream || b.direct - a.direct || b.sole - a.sole), [counts, order]);
  const maximum = rows[0]?.[order] || 1;
  const range = pageRange(rows.length, 6, page);
  const root = React.useRef<HTMLDivElement>(null);

  React.useLayoutEffect(() => {
    if (!restore.current) return;
    const buttons = root.current?.querySelectorAll<HTMLButtonElement>(".work-impact__trace");
    const button = Array.from(buttons ?? []).find(el => el.dataset.source === restore.current);
    const target = button ?? root.current?.querySelector("select");
    target?.focus({ preventScroll: true });
    target?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    restore.current = null;
  }, [restore]);

  return (
    <div className="work-impact__items" ref={root}>
      <div className="work-impact__tools">
        <strong>{plural(rows.length, "blocker")}</strong>
        <SelectField variant="chip" label="Rank by" ariaLabel="Rank blockers by"
          options={IMPACT_METRICS} value={order}
          onChange={value => change({ order: value as ImpactOrder, page: 0 })} />
        <LinkPages range={range} label="blockers" onChange={page => change({ order, page })} />
      </div>
      <p className="work-impact__hint">{IMPACT_METRICS.find(metric => metric.value === order)?.hint}</p>
      {rows.slice(range.start, range.end).map(row => (
        <div className="work-impact__row" key={row.item.id}>
          {card(row.item)}
          <button type="button" className="work-impact__trace" data-source={row.item.id}
            title="Trace this item’s links" onClick={() => trace(row.item.id)}>
            <span className="cc-visually-hidden">Trace from {row.item.title}. </span>
            <span className="work-impact__counts">
              {IMPACT_METRICS.map(({ value, label }) => (
                <span key={value} data-ranked={value === order || undefined}>
                  {value === "sole" ? (
                    <><span>Only blocker<span className="work-impact__for"> for</span></span> <b>{row.sole.toLocaleString()}</b></>
                  ) : <><b>{row[value].toLocaleString()}</b> {label.toLowerCase()}</>}
                </span>
              ))}
            </span>
            <span className="work-impact__bar" aria-hidden="true">
              <span style={{ width: `${100 * row[order] / maximum}%` }} />
            </span>
            <KitGlyph name="graph" />
          </button>
        </div>
      ))}
    </div>
  );
}

function LinkList({ model, links, card, critical, highlightCriticalPath, page, setPage }: LinksProps & {
  page: number;
  setPage: (value: number) => void;
}) {
  const range = pageRange(links.length, 6, page);
  return (
    <>
      {range.total > 1 ? (
        <div className="work-links__list-pages">
          <LinkPages range={range} label="links" onChange={setPage} />
        </div>
      ) : null}
      {links.slice(range.start, range.end).map(link => (
        <div key={link.id} className="work-map__pair" data-testid="workgraph-overview-link">
          {card(model.items.get(link.from)!)}
          <span className="work-map__line" data-critical={highlightCriticalPath && critical.has(link.id) || undefined}
            data-directed={isDirected(link) || undefined}>
            <span>{workGraphEdgeWord(link.kind)}</span>
            <Arrow directed={isDirected(link)} />
          </span>
          {card(model.items.get(link.to)!)}
        </div>
      ))}
    </>
  );
}

// Observe the viewport, not each new set of neighbor cards. In a short
// split the pane itself scrolls and the map can grow to its content.
function useTraceShape() {
  const [section, attach] = React.useState<HTMLElement | null>(null);
  const [shape, setShape] = React.useState<"wide" | "short" | "stacked">("wide");
  const [shortHeight, setShortHeight] = React.useState(0);
  React.useLayoutEffect(() => {
    const canvas = section?.closest<HTMLElement>(".workgraph-graph__main");
    if (!canvas) return;
    const pane = canvas.closest<HTMLElement>(".pane__body");
    const resize = () => {
      const width = canvas.clientWidth;
      const height = Math.min(canvas.clientHeight, pane?.clientHeight ?? Infinity);
      if (!width || !height) return;
      setShape(width < 652 ? "stacked" : height < 390 ? "short" : "wide");
      // Keep the focused step visible after the new layout commits,
      // including when a short pane shrinks within the same breakpoint.
      setShortHeight(height <= 340 ? height : 0);
    };
    resize();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(resize);
    observer.observe(canvas);
    if (pane) observer.observe(pane);
    return () => observer.disconnect();
  }, [section]);
  return [attach, shape, shortHeight] as const;
}

/** Connect a bounded set of adjacent cards. Coordinates are fractions of
 * equal-height rows, so resizing the pane needs no DOM measurements. */
function Branches({ model, links, card, critical, highlightCriticalPath, side, onTrace, size, offsets, anchor }: LinksProps & {
  side: "before" | "after";
  onTrace: (id: string) => void;
  size: number;
  offsets: Map<string, number>;
  anchor: string;
}) {
  const key = side + ":" + anchor;
  const [offset, setOffset] = React.useState(() => offsets.get(key) ?? 0);
  const range = pageRange(links.length, size, Math.floor(offset / size));
  const visible = links.slice(range.start, range.end);
  const before = side === "before";
  const label = before ? "incoming links" : "outgoing links";
  const target = (link: WorkGraphModelLink) => model.items.get(before ? link.from : link.to)!;
  const isCritical = (link: WorkGraphModelLink) => highlightCriticalPath && critical.has(link.id);
  return (
    <div className="work-links__branch" data-side={side} role="group" aria-label={`${links.length} ${label}`}>
      <div className="work-links__rows">
        {visible.map((link, index) => {
          const item = target(link);
          const directed = isDirected(link);
          const y = (index + 0.5) * 100 / visible.length;
          const curve = before ? `M0 ${y} H57 C85 ${y} 78 50 100 50` : `M0 50 C22 50 15 ${y} 43 ${y} H100`;
          return (
            <div className="work-links__row" key={link.id} data-critical={isCritical(link) || undefined}
              data-testid="workgraph-trace-link" data-neighbor-id={item.id}>
              <div className="work-links__node">
                {card(item)}
                <IconButton size="sm" glyph="graph" label={`Trace from ${item.title}`}
                  title="Follow this item’s links" onClick={() => onTrace(item.id)} />
              </div>
              <svg className="work-links__curve" viewBox="0 0 100 100" preserveAspectRatio="none" aria-hidden="true">
                <path d={curve} vectorEffect="non-scaling-stroke" fill="none" stroke="currentColor"
                  strokeWidth={isCritical(link) ? 2 : 1.25} strokeDasharray={directed ? undefined : "4 3"} />
              </svg>
              <span className="work-links__word" title={workGraphEdgeWord(link.kind)}>
                <span>{workGraphEdgeWord(link.kind)}</span>
                <Arrow directed={directed} />
              </span>
            </div>
          );
        })}
      </div>
      {size === 1 || range.total > 1 ? (
        <div className="work-links__pages">
          <span>{before ? "Incoming" : "Outgoing"}</span>
          <LinkPages range={range} label={label} onChange={index => {
            offsets.set(key, index * size);
            setOffset(index * size);
          }} />
        </div>
      ) : null}
    </div>
  );
}

// A single path per status keeps the slider cheap even when entire
// stretches of a dependency chain are blocked. Coalesce nearby marks
// only in the drawing. Every flagged step remains directly reachable.
function pathAlerts(model: WorkGraphModel, route: readonly string[]) {
  const flagged = { blocked: [] as number[], failed: [] as number[] };
  for (const [step, id] of route.entries()) {
    const status = model.items.get(id)?.status;
    if (status === "blocked" || status === "failed") flagged[status].push(step);
  }
  return (["blocked", "failed"] as const).flatMap(status => {
    const steps = flagged[status];
    if (!steps.length) return [];
    const marks = new Set(steps.map(step => Math.round(step * 256 / (route.length - 1))));
    const d = Array.from(marks, x => `M${x} 3v10`).join("");
    return [{ status, steps, d }];
  });
}

function PathPosition({ model, route, id, choose, jump }: {
  model: WorkGraphModel;
  route: readonly string[];
  id: string;
  choose: (id: string) => void;
  jump: (id: string) => void;
}) {
  const alerts = React.useMemo(() => pathAlerts(model, route), [model, route]);
  const step = route.indexOf(id);
  if (!route.length) return null;
  if (step === -1) return (
    <Button size="sm" variant="ghost" onClick={() => jump(route[0]!)}>
      Show critical path · {plural(route.length, "step")}
    </Button>
  );
  const item = model.items.get(id)!;
  return (
    <div className="work-links__path">
      <span className="work-links__caption">
        Critical path
        {alerts.map(({ status, steps }) => {
          const next = steps.find(value => value > step) ?? steps[0]!;
          const selected = next === step;
          const destination = route[next]!;
          const count = `${steps.length.toLocaleString()} ${status}`;
          return (
            <button type="button" className="work-links__alert" data-state={status} key={status}
              aria-label={`Next ${status} step, ${count}, step ${(next + 1).toLocaleString()} of ${route.length.toLocaleString()}`}
              title={`Step ${next + 1} · ${model.items.get(destination)?.title}`}
              aria-disabled={selected || undefined}
              onClick={() => { if (!selected) jump(destination); }}>
              <span className="work-map__mark" />{count}
              <KitGlyph name={selected ? "check" : "arrow-right"} />
            </button>
          );
        })}
      </span>
      <span className="work-links__slider">
        <span className="work-links__rail" aria-hidden="true">
          <span style={{ width: `${step * 100 / (route.length - 1)}%` }} />
          {alerts.length > 0 && (
            <svg viewBox="0 0 256 16" preserveAspectRatio="none">
              {alerts.map(({ status, d }) => (
                <path key={status} data-state={status} d={d} stroke="var(--_wg-status)" strokeWidth="3"
                  strokeLinecap="round" vectorEffect="non-scaling-stroke" />
              ))}
            </svg>
          )}
        </span>
        <input type="range" min={1} max={route.length} value={step + 1}
          aria-label="Critical path step"
          aria-valuetext={`Step ${(step + 1).toLocaleString()} of ${route.length.toLocaleString()} · ${item.title} · ${workStateLabel(workState(item))}`}
          onChange={event => choose(route[event.target.valueAsNumber - 1]!)} />
      </span>
      <span className="work-links__jump">
        Step <JumpNumber value={step + 1} max={route.length} label="Jump to step" onChange={value => choose(route[value - 1]!)} />
        of {route.length.toLocaleString()}
      </span>
    </div>
  );
}

export function WorkGraphLinks(props: LinksProps) {
  const { model, links, card, initialId, highlightCriticalPath } = props;
  const directory = useAgentDirectory();
  const index = React.useMemo(() => indexWorkGraphLinks(links, model), [links, model]);
  const [mode, setMode] = React.useState<"trace" | "impact" | "list" | null>(null);
  const [listPage, setListPage] = React.useState(0);
  const [impact, setImpact] = React.useState<ImpactView>({ order: "downstream", page: 0 });
  const [group, setGroup] = React.useState<GroupView | null>(null);
  const restoreImpact = React.useRef<string | null>(null);
  const [trail, setTrail] = React.useState<{ id: string; fromImpact?: { id: string; group: GroupView | null } }[]>([]);
  const [cursor, setCursor] = React.useState<string | null>(null);
  // Remember the first neighbor, not just its page. A drawer can change
  // the number of cards that fit on each side while traversing the graph.
  const offsets = React.useMemo(() => new Map<string, number>(), [props.filterKey]);
  const scope = React.useRef(props.filterKey);
  const [measure, shape, shortHeight] = useTraceShape();
  const branchSize = shape === "wide" ? BRANCH_SIZE : 1;
  const primary = React.useRef<HTMLDivElement>(null);
  const controls = React.useRef<HTMLDivElement>(null);
  const moveFocus = React.useRef(false);
  // Keep the chosen link view, grouping and ranking across searches.
  // Positions and trace history belong to the previous set of results.
  React.useLayoutEffect(() => {
    if (scope.current === props.filterKey) return;
    scope.current = props.filterKey;
    moveFocus.current = false;
    restoreImpact.current = null;
    setListPage(0);
    setImpact(prev => prev.page ? { ...prev, page: 0 } : prev);
    setGroup(prev => prev && (prev.page || prev.pair || prev.filter) ? { by: prev.by, page: 0 } : prev);
    setTrail(prev => prev.length ? [] : prev);
    setCursor(null);
  }, [props.filterKey]);
  const current = index.neighbors.get(cursor ?? initialId ?? "") ?? index.start;
  const trace = Boolean(initialId) || links.length > 3;
  const showImpact = trace && mode === "impact" && index.hasImpact;
  const showTrace = trace && !showImpact && mode !== "list" && (mode === "trace" || !!initialId || index.hasBranches);
  React.useLayoutEffect(() => {
    if (moveFocus.current) {
      moveFocus.current = false;
      primary.current?.querySelector<HTMLButtonElement>(".work-map__item")?.focus({ preventScroll: true });
    } else if (!shortHeight || !controls.current?.contains(document.activeElement)) {
      return;
    }
    primary.current?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [current?.id, showTrace, shape, shortHeight]);
  React.useLayoutEffect(() => {
    const id = props.reveal?.id;
    if (id && index.neighbors.has(id)) {
      setCursor(id);
      setMode("trace");
    }
  }, [props.reveal]);
  if (!current || props.hidden) return null;
  const choose = (id: string, fromGraph = false) => {
    moveFocus.current = fromGraph && (id !== current.id || !showTrace);
    if (id !== current.id || showImpact) {
      setTrail(history => [...history.slice(-31), { id: current.id, fromImpact: showImpact ? { id, group } : undefined }]);
    }
    setCursor(id);
    setMode("trace");
  };
  let last = trail.length - 1;
  while (last >= 0 && !index.neighbors.has(trail[last]!.id)) last--;
  const hasBefore = current.before.length > 0;
  const hasAfter = current.after.length > 0;
  const active = model.items.get(current.id)!;
  const incoming = showTrace && hasBefore ? (
    <Branches {...props} key={"before:" + current.id + ":" + (props.filterKey ?? "")} side="before"
      links={current.before} anchor={current.id} offsets={offsets} size={branchSize} onTrace={id => choose(id, true)} />
  ) : null;
  return (
    <section data-section="links" ref={measure}>
      <div className="work-map__head" data-link-modes={trace || undefined}>
        <h4><span>Linked work</span> <small>{plural(links.length, "link")}</small></h4>
        {trace ? (
          <>
            <SearchPicker noun="linked item" label="Find a linked item" caption="Find item"
              className="work-links__find" searchIcon searchPlaceholder="Search by item, holder or ID"
              value={current.id} testId="workgraph-trace-find" onChange={id => choose(id)}
              choices={() => Array.from(index.neighbors.values(), node => {
                const item = model.items.get(node.id)!;
                const holder = workGraphHolderOf(item, directory);
                const detail = `${workStateLabel(workState(item))} · ${holder.name}`;
                return {
                  key: node.id, label: item.title, detail,
                  count: node.before.length + node.after.length,
                  search: [node.id, item.title, detail].join(" ").toLowerCase(),
                };
              })} />
            <SegmentedControl ariaLabel="Linked work" options={index.hasImpact ? WITH_IMPACT : MODES}
              value={showImpact ? "impact" : showTrace ? "trace" : "list"}
              onChange={setMode} testId="workgraph-link-mode" />
          </>
        ) : null}
      </div>
      {showImpact ? (
        <Impact {...props} view={impact} change={setImpact} group={group} setGroup={setGroup}
          trace={id => choose(id, true)} restore={restoreImpact} />
      ) : showTrace ? (
        <>
          <div className="work-links__navigation" ref={controls}>
            {last >= 0 ? (
              <Button size="sm" variant="ghost" onClick={() => {
                const previous = trail[last]!;
                if (previous.fromImpact && index.hasImpact) {
                  restoreImpact.current = previous.fromImpact.id;
                  setGroup(previous.fromImpact.group);
                  setMode("impact");
                } else {
                  moveFocus.current = true;
                }
                setCursor(previous.id);
                setTrail(trail.slice(0, last));
              }} data-testid="workgraph-trace-back">
                <KitGlyph name="arrow-right" /> Back
              </Button>
            ) : null}
            {highlightCriticalPath && index.route.length ? (
              <PathPosition model={model} route={index.route} id={current.id} choose={setCursor} jump={choose} />
            ) : (
              <span className="work-links__hint">
                {plural(current.before.length + current.after.length, "link")} on this item
                {" · "}Follow a link with <KitGlyph name="graph" />
              </span>
            )}
          </div>
          <div className="work-links" data-before={hasBefore || undefined} data-after={hasAfter || undefined}>
            {shape !== "stacked" && incoming}
            <div className="work-links__center" ref={primary} data-testid="workgraph-trace-center">
              {card(active)}
            </div>
            {shape === "stacked" && incoming}
            {hasAfter ? <Branches {...props} key={"after:" + current.id + ":" + (props.filterKey ?? "")} side="after"
              links={current.after} anchor={current.id} offsets={offsets} size={branchSize} onTrace={id => choose(id, true)} /> : null}
          </div>
        </>
      ) : <LinkList {...props} page={listPage} setPage={setListPage} />}
    </section>
  );
}
