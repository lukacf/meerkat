import React from "react";
import { AgentAvatar, Button, KitGlyph, SegmentedControl, plural, useAgentDirectory } from "../../../packages/console-components/src/panel-kit";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import { RangePager, pageRange } from "../../../packages/console-components/src/panel-kit/page-controls";
import type { VizRelation } from "../../../packages/console-components/src/viz";
import { workGraphHolderOf } from "../lib/workgraph-filter";
import { workGraphEdgeWord, workGraphStatusWord } from "../lib/workgraph-layout";
import type { WorkGraphModel, WorkGraphModelItem, WorkGraphModelLink } from "../lib/workgraph-layout";
import {
  buildWorkGraphOverview, groupBreakdown, orderedGroupItems, workState, workStateLabel,
} from "../lib/workgraph-overview";
import type { WorkGroup, WorkGroupBy } from "../lib/workgraph-overview";

type WorkGraphOverviewProps = {
  model: WorkGraphModel;
  visible: ReadonlySet<string>;
  context?: ReadonlySet<string>;
  hiddenRelations: readonly VizRelation[];
  highlightCriticalPath: boolean;
  onCards: () => void;
  hidden: boolean;
  selectedId?: string;
  onSelect?: (id: string | null) => void;
  returnTarget: React.MutableRefObject<HTMLButtonElement | null>;
};

/** Size in readable cards. Keep links between real endpoints, even if a link
 * crosses goals. A group is a way into the ledger, never a made-up edge. */
function Connector({ link, critical }: { link: WorkGraphModelLink; critical: boolean }) {
  const directed = link.relation === "blocks" || link.kind === "supersedes" || link.kind === "derived_from";
  return (
    <span className="work-map__line" data-critical={critical || undefined} data-directed={directed || undefined}>
      <span>{workGraphEdgeWord(link.kind)}</span>
      <svg width="8" height="12" viewBox="0 0 8 12" aria-hidden="true">
        {directed ? <path d="M1 1L6 6L1 11" fill="none" stroke="currentColor" strokeWidth="1.6" />
          : <circle cx="5" cy="6" r="2.5" fill="currentColor" />}
      </svg>
    </span>
  );
}

function GroupCard({ group, onOpen }: { group: WorkGroup; onOpen: () => void }) {
  const breakdown = groupBreakdown(group);
  const summary = breakdown.map(({ count, label }) => count + " " + label.toLowerCase()).join(" · ");
  const byStatus = group.type === "status";
  return (
    <button type="button" className="work-map__card work-map__group" onClick={onOpen}
      title={group.name + " · " + summary} data-group={group.key}
      aria-label={`Open ${group.name}, ${plural(group.items.length, "item")}${byStatus ? "" : ", " + summary}`}>
      <span className="work-map__name">
        {group.type === "goal" ? <KitGlyph name="flag" /> : byStatus
          ? <span className="work-map__mark" data-state={breakdown[0]?.state} />
          : <AgentAvatar name={group.name} />}
        <span className="work-map__title"><NumberedName>{group.name}</NumberedName></span>
        <strong>{group.items.length}</strong><KitGlyph name="chevron" />
      </span>
      {!byStatus ? (
        <>
          <span className="work-map__bar" aria-hidden="true">
            {breakdown.map(({ state, count }) => <span key={state} data-state={state} style={{ flexGrow: count }} />)}
          </span>
          <span className="work-map__summary">{summary}</span>
        </>
      ) : null}
    </button>
  );
}

const GROUP_OPTIONS = [
  { id: "holder", label: "Holder" }, { id: "status", label: "Status" },
] as const;

export function WorkGraphOverview({
  model, visible, context, hiddenRelations, highlightCriticalPath, hidden, onCards, selectedId, onSelect, returnTarget,
}: WorkGraphOverviewProps) {
  const directory = useAgentDirectory();
  const map = React.useMemo(() => buildWorkGraphOverview(model, visible, context, hiddenRelations, directory),
    [model, visible, context, hiddenRelations, directory]);
  const [by, setBy] = React.useState<WorkGroupBy>(map.groupBy);
  const [open, setOpen] = React.useState<string | null>(null);
  const [pages, setPages] = React.useState<Record<string, number>>({});
  const scroll = React.useRef<HTMLDivElement>(null);
  const back = React.useRef<HTMLButtonElement>(null);
  const position = React.useRef(0);
  const previous = React.useRef<string | null>(null);
  const group = map.goals.find(g => g.key === open) ?? map[by].find(g => g.key === open);
  const items = React.useMemo(() => group ? orderedGroupItems(group) : [], [group]);

  // A refresh can remove the last item in the group. Return to the same
  // position and restore the button that opened it, if it still exists.
  React.useLayoutEffect(() => {
    const root = scroll.current;
    const wasOpen = previous.current;
    if (!root || wasOpen === (group?.key ?? null)) return;
    previous.current = group?.key ?? null;
    if (group) {
      root.scrollTop = 0;
      back.current?.focus({ preventScroll: true });
    } else {
      setOpen(null);
      root.scrollTop = position.current;
      const button = Array.from(root.querySelectorAll<HTMLButtonElement>("[data-group]"))
        .find(node => node.dataset.group === wasOpen);
      (button ?? root).focus({ preventScroll: true });
    }
  }, [group?.key]);

  const page = (key: string, count: number, size: number, label: string) => {
    const range = pageRange(count, size, pages[key] ?? 0);
    const controls = <RangePager range={range} label={label} onChange={index => {
      setPages(current => ({ ...current, [key]: index }));
      const root = scroll.current;
      const section = root?.querySelector<HTMLElement>(`[data-section="${key}"]`);
      if (root && section) {
        const offset = section.getBoundingClientRect().top - root.getBoundingClientRect().top;
        if (offset < 0) root.scrollTop += offset - 6;
      }
    }} />;
    return { ...range, controls };
  };
  const links = page("links", map.links.length, 3, "links");
  const goals = page("goals", map.goals.length, 12, "goals");
  const other = page(by, map[by].length, 24, by === "status" ? "statuses" : "holders");
  const detail = page("items", items.length, 24, "group items");

  const card = (item: WorkGraphModelItem) => {
    const holder = workGraphHolderOf(item, directory);
    const state = workState(item);
    const label = state === "other" ? workGraphStatusWord(item.status) : workStateLabel(state);
    const parent = item.goalId && !item.isGoal ? model.items.get(item.goalId)?.title : undefined;
    const selected = selectedId === item.id;
    return (
      <button key={item.id} type="button" className="work-map__card work-map__item"
        data-item-id={item.id} aria-pressed={selected} title={[item.title, label, holder.name, parent].filter(Boolean).join(" · ")}
        onClick={event => {
          returnTarget.current = event.currentTarget;
          onSelect?.(selected ? null : item.id);
        }}>
        <span className="work-map__name">
          {item.isGoal ? <KitGlyph name="flag" /> : null}
          <span className="work-map__title">{item.title}</span>
        </span>
        <span className="work-map__meta">
          <span className="work-map__status" data-state={state}><span className="work-map__mark" />{label}</span>
          <span title={holder.name}><NumberedName>{holder.name}</NumberedName></span>
          {parent && group?.type !== "goal" ? <span className="work-map__parent">{parent}</span> : null}
          {context?.has(item.id) ? <span>Context</span> : null}
        </span>
      </button>
    );
  };
  const enter = (row: WorkGroup) => {
    position.current = scroll.current?.scrollTop ?? 0;
    setPages(current => ({ ...current, items: 0 }));
    setOpen(row.key);
  };
  const groups = (list: WorkGroup[], range: { start: number; end: number }) => (
    <div className="work-map__grid">
      {list.slice(range.start, range.end).map(row => (
        <GroupCard key={row.key} group={row} onOpen={() => enter(row)} />
      ))}
    </div>
  );
  // If nothing has been linked or grouped into goals yet, give each status
  // a lane with real, actionable work straight away.
  const lanes = !map.links.length && !map.goals.length && by === "status";

  return (
    <>
      <div hidden={hidden} className="work-map" data-testid="workgraph-overview" ref={scroll}
        role="region" aria-label="WorkGraph overview" tabIndex={-1}
        onKeyDown={event => {
          if (event.key === "Escape" && group && !selectedId && !(event.target instanceof HTMLSelectElement)) {
            event.stopPropagation();
            setOpen(null);
          }
        }}>
        {group ? (
          <section data-section="items">
            <div className="work-map__head">
              <button type="button" ref={back} className="work-map__back" onClick={() => setOpen(null)}>
                <KitGlyph name="arrow-right" /> Overview
              </button>
              <h4 title={group.name}><span><NumberedName>{group.name}</NumberedName></span> <small>{plural(items.length, "item")}</small></h4>
              {detail.controls}
            </div>
            <div className="work-map__grid work-map__items">
              {items.slice(detail.start, detail.end).map(card)}
            </div>
          </section>
        ) : (
          <>
            {map.links.length ? (
              <section data-section="links">
                <div className="work-map__head">
                  <h4>Linked work <small>{plural(map.links.length, "link")}</small></h4>
                  {links.controls}
                </div>
                {map.links.slice(links.start, links.end).map(link => (
                  <div key={link.id} className="work-map__pair" data-testid="workgraph-overview-link">
                    {card(model.items.get(link.from)!)}
                    <Connector link={link} critical={highlightCriticalPath && map.critical.has(link.id)} />
                    {card(model.items.get(link.to)!)}
                  </div>
                ))}
              </section>
            ) : null}
            {map.goals.length ? (
              <section data-section="goals">
                <div className="work-map__head">
                  <h4>Goals <small>{plural(map.goalCount, "item")}</small></h4>
                  {goals.controls}
                </div>
                {groups(map.goals, goals)}
              </section>
            ) : null}
            {map.otherCount ? (
              <section data-section={by}>
                <div className="work-map__head">
                  <h4>{map.goalCount ? "Other work" : "Work by " + by} <small>{plural(map.otherCount, "item")}</small></h4>
                  <SegmentedControl options={GROUP_OPTIONS} value={by} onChange={setBy} ariaLabel="Group work by" />
                  {other.controls}
                </div>
                {lanes ? (
                  <div className="work-map__grid work-map__lanes">
                    {map.status.map(row => (
                      <div key={row.key} className="work-map__lane">
                        <GroupCard group={row} onOpen={() => enter(row)} />
                        {row.items.slice(0, 5).map(card)}
                        {row.items.length > 5 ? (
                          <Button size="sm" variant="ghost" aria-label={`Show all ${row.items.length} · ${row.name}`} onClick={() => enter(row)}>
                            Show all {row.items.length} <KitGlyph name="arrow-right" />
                          </Button>
                        ) : null}
                      </div>
                    ))}
                  </div>
                ) : groups(map[by], other)}
              </section>
            ) : null}
          </>
        )}
      </div>
      <div hidden={hidden} className="workgraph-graph__bar">
        <span className="work-map__note">
          {group ? group.name : map.links.length || map.goalCount ? "Overview" : "No visible links"}
          {" · "}{plural(group ? items.length : map.goalCount + map.otherCount, "item")}
        </span>
        <Button size="sm" data-testid="workgraph-show-cards" onClick={onCards}>
          <KitGlyph name="graph" /> Card view
        </Button>
      </div>
    </>
  );
}
