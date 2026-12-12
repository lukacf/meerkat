import React from "react";
import { Button, IconButton, KitGlyph, SegmentedControl, SelectField, plural, useAgentDirectory } from "../../../packages/console-components/src/panel-kit";
import { PageControls, RangePager, pageRange } from "../../../packages/console-components/src/panel-kit/page-controls";
import { SearchPicker } from "../../../packages/console-components/src/panel-kit/search-picker";
import { useMeasuredWidth } from "../lib/use-element-width";
import { workGraphHolderOf } from "../lib/workgraph-filter";
import { workGraphEdgeWord } from "../lib/workgraph-layout";
import type { WorkGraphModel, WorkGraphModelItem, WorkGraphModelLink } from "../lib/workgraph-layout";
import { indexWorkGraphLinks, workGraphImpact, workState, workStateLabel } from "../lib/workgraph-overview";

type LinksProps = {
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
        of {range.total}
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

function ImpactRows({ model, links, card, view, change, trace, restore }: LinksProps & {
  view: ImpactView;
  change: (view: ImpactView) => void;
  trace: (id: string) => void;
  restore: React.MutableRefObject<string | null>;
}) {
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
    <div className="work-impact" ref={root} data-testid="workgraph-impact">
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

/** Connect a bounded set of adjacent cards. Coordinates are fractions of
 * equal-height rows, so resizing the pane needs no DOM measurements. */
function Branches({ model, links, card, critical, highlightCriticalPath, side, onTrace, size, offsets, anchor }: LinksProps & {
  side: "before" | "after";
  onTrace: (id: string) => void;
  size: number;
  offsets: React.MutableRefObject<Map<string, number>>;
  anchor: string;
}) {
  const key = side + ":" + anchor;
  const [offset, setOffset] = React.useState(() => offsets.current.get(key) ?? 0);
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
      {range.total > 1 ? (
        <div className="work-links__pages">
          <LinkPages range={range} label={label} onChange={index => {
            offsets.current.set(key, index * size);
            setOffset(index * size);
          }} />
        </div>
      ) : null}
    </div>
  );
}

function PathPosition({ model, route, id, choose }: {
  model: WorkGraphModel;
  route: readonly string[];
  id: string;
  choose: (id: string) => void;
}) {
  const step = route.indexOf(id);
  if (!route.length) return null;
  if (step === -1) return (
    <Button size="sm" variant="ghost" onClick={() => choose(route[0]!)}>
      Show critical path · {plural(route.length, "step")}
    </Button>
  );
  return (
    <div className="work-links__path">
      <span>Critical path</span>
      <input type="range" min={1} max={route.length} value={step + 1}
        aria-label="Critical path step"
        aria-valuetext={`Step ${step + 1} of ${route.length} · ${model.items.get(id)?.title}`}
        onChange={event => choose(route[event.target.valueAsNumber - 1]!)} />
      <span className="work-links__jump">
        Step <JumpNumber value={step + 1} max={route.length} label="Jump to step" onChange={value => choose(route[value - 1]!)} />
        of {route.length}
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
  const restoreImpact = React.useRef<string | null>(null);
  const [trail, setTrail] = React.useState<{ id: string; fromImpact?: string }[]>([]);
  const [cursor, setCursor] = React.useState<string | null>(null);
  // Remember the first neighbor, not just its page. A drawer can change
  // the number of cards that fit on each side while traversing the graph.
  const offsets = React.useRef(new Map<string, number>());
  const [measure, width] = useMeasuredWidth<HTMLElement>();
  const branchSize = width && width < 600 ? 1 : BRANCH_SIZE;
  const primary = React.useRef<HTMLDivElement>(null);
  const moveFocus = React.useRef(false);
  const current = index.neighbors.get(cursor ?? initialId ?? "") ?? index.start;
  const trace = Boolean(initialId) || links.length > 3;
  const showImpact = trace && mode === "impact" && index.hasImpact;
  const showTrace = trace && !showImpact && mode !== "list" && (mode === "trace" || !!initialId || index.hasBranches);
  React.useLayoutEffect(() => {
    if (!moveFocus.current) return;
    moveFocus.current = false;
    primary.current?.querySelector<HTMLButtonElement>(".work-map__item")?.focus({ preventScroll: true });
    primary.current?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [current?.id, showTrace]);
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
      setTrail(history => [...history.slice(-31), { id: current.id, fromImpact: showImpact ? id : undefined }]);
    }
    setCursor(id);
    setMode("trace");
  };
  let last = trail.length - 1;
  while (last >= 0 && !index.neighbors.has(trail[last]!.id)) last--;
  const hasBefore = current.before.length > 0;
  const hasAfter = current.after.length > 0;
  const active = model.items.get(current.id)!;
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
        <ImpactRows {...props} view={impact} change={setImpact} trace={id => choose(id, true)} restore={restoreImpact} />
      ) : showTrace ? (
        <>
          <div className="work-links__navigation">
            {last >= 0 ? (
              <Button size="sm" variant="ghost" onClick={() => {
                const previous = trail[last]!;
                if (previous.fromImpact && index.hasImpact) {
                  restoreImpact.current = previous.fromImpact;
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
              <PathPosition model={model} route={index.route} id={current.id} choose={setCursor} />
            ) : (
              <span className="work-links__hint">
                {plural(current.before.length + current.after.length, "link")} on this item
                {" · "}Follow a link with <KitGlyph name="graph" />
              </span>
            )}
          </div>
          <div className="work-links" data-before={hasBefore || undefined} data-after={hasAfter || undefined}>
            {hasBefore ? <Branches {...props} key={"before:" + current.id} side="before"
              links={current.before} anchor={current.id} offsets={offsets} size={branchSize} onTrace={id => choose(id, true)} /> : null}
            <div className="work-links__center" ref={primary} data-testid="workgraph-trace-center">
              {card(active)}
            </div>
            {hasAfter ? <Branches {...props} key={"after:" + current.id} side="after"
              links={current.after} anchor={current.id} offsets={offsets} size={branchSize} onTrace={id => choose(id, true)} /> : null}
          </div>
        </>
      ) : <LinkList {...props} page={listPage} setPage={setListPage} />}
    </section>
  );
}
