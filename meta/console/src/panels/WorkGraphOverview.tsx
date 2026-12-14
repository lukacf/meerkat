import React from "react";
import { AgentAvatar, Button, KitGlyph, SegmentedControl, plural, useAgentDirectory } from "../../../packages/console-components/src/panel-kit";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import { RangePager, pageRange } from "../../../packages/console-components/src/panel-kit/page-controls";
import { workGraphHolderOf } from "../lib/workgraph-filter";
import { WorkGraphLinks } from "./WorkGraphLinks";
import { workGraphStatusWord } from "../lib/workgraph-layout";
import type { WorkGraphModel, WorkGraphModelItem, WorkGraphModelLink } from "../lib/workgraph-layout";
import {
  findWorkGroup, groupBreakdown, orderedGroupItems, orderWorkLinks, workState, workStateLabel,
} from "../lib/workgraph-overview";
import type { WorkGroup, WorkGroupBy, WorkOverview } from "../lib/workgraph-overview";

const GROUP_PAGE_SIZE = 24;
// Five whole list pages, plus at most one nested goal per card and
// the shared top goal, fit below the 300-node limit even on a deep tree.
const GROUP_CARD_COUNT = GROUP_PAGE_SIZE * 5;

export function groupCardPage(group: WorkGroup, anchor?: string, requested = 0) {
  const items = group.items.length > GROUP_CARD_COUNT ? orderedGroupItems(group) : group.items;
  const at = anchor ? items.findIndex(item => item.id === anchor) : -1;
  const range = pageRange(items.length, GROUP_CARD_COUNT, at < 0 ? requested : Math.floor(at / GROUP_CARD_COUNT));
  const ids = new Set<string>();
  const headers = new Set<string>();
  for (const item of items.slice(range.start, range.end)) {
    ids.add(item.id);
    if (item.goalId) {
      headers.add(item.goalId);
      if (item.frameId) headers.add(item.frameId);
    }
  }
  // Bring the frame titles with their children, even when the titles
  // match a different page or were added for context by the filters.
  const context = new Set<string>();
  for (const id of headers) {
    if (!ids.has(id)) context.add(id);
    ids.add(id);
  }
  return { range, ids, context, headers };
}

type WorkGraphOverviewProps = {
  filterKey?: string;
  model: WorkGraphModel;
  map: WorkOverview;
  context?: ReadonlySet<string>;
  highlightCriticalPath: boolean;
  onCards: (groupKey?: string, anchor?: string) => void;
  browseGroup?: React.Ref<() => boolean>;
  onBrowse?: (by?: WorkGroup["type"], groupKey?: string, anchor?: string) => void;
  inCards: boolean;
  footer?: React.ReactNode;
  hidden: boolean;
  selectedId?: string;
  onSelect?: (id: string | null) => void;
  returnTarget: React.MutableRefObject<HTMLButtonElement | null>;
};


type MapCards = Pick<WorkGraphOverviewProps, "model" | "context" | "selectedId" | "onSelect" | "returnTarget">;

function useMapCards({ model, context, selectedId, onSelect, returnTarget }: MapCards, underGoal = false) {
  const directory = useAgentDirectory();
  return (item: WorkGraphModelItem) => {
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
          {parent && !underGoal ? <span className="work-map__parent">{parent}</span> : null}
          {context?.has(item.id) ? <span>Context</span> : null}
        </span>
      </button>
    );
  };
}

/** An item's full reachable set, including filtered-out and finished
 * prerequisites. Each neighbor is brought in at reading size on demand. */
export function WorkGraphDependencyMap({ links, focusId, highlightCriticalPath, reveal, ...props }: MapCards & {
  links: readonly WorkGraphModelLink[];
  focusId: string;
  highlightCriticalPath: boolean;
  reveal: { id: string } | null;
}) {
  const { model } = props;
  const card = useMapCards(props);
  const ordered = React.useMemo(() => orderWorkLinks(model, links), [model, links]);
  return (
    <div className="work-map work-map--focus" data-testid="workgraph-dependency-map"
      role="region" aria-label="Dependencies" tabIndex={-1}>
      <WorkGraphLinks model={model} initialId={focusId} reveal={reveal} {...ordered}
        highlightCriticalPath={highlightCriticalPath} card={card} />
    </div>
  );
}

function GroupCard({ group, onOpen }: { group: WorkGroup; onOpen: () => void }) {
  const breakdown = groupBreakdown(group);
  const summary = breakdown.map(({ count, label }) => count.toLocaleString() + " " + label.toLowerCase()).join(" · ");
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
        <strong>{group.items.length.toLocaleString()}</strong><KitGlyph name="chevron" />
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

// The short layout scrolls from the filters through the entire map in
// one pane. In a taller window only the map itself moves.
function scrollSurface(root: HTMLElement) {
  return root.ownerDocument.defaultView?.getComputedStyle(root).overflowY === "visible"
    ? root.closest<HTMLElement>(".workgraph") ?? root : root;
}

const GROUP_OPTIONS = [
  { id: "holder", label: "Holder" }, { id: "status", label: "Status" },
] as const;

export function WorkGraphOverview({
  model, map, context, filterKey, highlightCriticalPath, hidden, inCards, onCards, onBrowse, browseGroup, footer, selectedId, onSelect, returnTarget,
}: WorkGraphOverviewProps) {
  const [by, setBy] = React.useState<WorkGroupBy>(map.groupBy);
  const [open, setOpen] = React.useState<string | null>(null);
  const [pages, setPages] = React.useState<Record<string, number>>({});
  const scroll = React.useRef<HTMLDivElement>(null);
  const back = React.useRef<HTMLButtonElement>(null);
  const position = React.useRef(0);
  const beforeCards = React.useRef<number | null>(null);
  const previous = React.useRef<string | null>(null);
  const scope = React.useRef(filterKey);
  const group = findWorkGroup(map, open);
  const items = React.useMemo(() => group ? orderedGroupItems(group) : [], [group]);

  // A refresh can remove the last item in the group. Return to the same
  // position and restore the button that opened it, if it still exists.
  React.useLayoutEffect(() => {
    const root = scroll.current;
    // A search starts at the first matching group. Keep the grouping
    // choice and never move focus out of the field as its results change.
    if (scope.current !== filterKey) {
      scope.current = filterKey;
      previous.current = null;
      position.current = 0;
      beforeCards.current = null;
      if (root) root.scrollTop = 0;
      setOpen(null);
      setPages(current => Object.keys(current).length ? {} : current);
      return;
    }
    if (!root || hidden) {
      if (open && !group) setOpen(null);
      return;
    }
    if (beforeCards.current !== null) {
      scrollSurface(root).scrollTop = beforeCards.current;
      beforeCards.current = null;
    }
    const wasOpen = previous.current;
    if (wasOpen === (group?.key ?? null)) return;
    previous.current = group?.key ?? null;
    const surface = scrollSurface(root);
    if (group) {
      if (root === surface) root.scrollTop = 0;
      else surface.scrollTop += root.getBoundingClientRect().top - surface.getBoundingClientRect().top;
      back.current?.focus({ preventScroll: true });
    } else {
      setOpen(null);
      surface.scrollTop = position.current;
      const button = Array.from(root.querySelectorAll<HTMLButtonElement>("[data-group]"))
        .find(node => node.dataset.group === wasOpen);
      (button ?? root).focus({ preventScroll: true });
      button?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    }
  }, [open, group?.key, filterKey, hidden]);

  const leaveGroup = (event: React.KeyboardEvent) => {
    if (event.key === "Escape" && group && !selectedId && !event.defaultPrevented && !event.nativeEvent.isComposing
      && !(event.target instanceof HTMLSelectElement)) {
      event.stopPropagation();
      setOpen(null);
    }
  };

  const openCards = (browse: boolean) => {
    const surface = scroll.current && scrollSurface(scroll.current);
    beforeCards.current = surface?.scrollTop ?? null;
    // The first task on a later page can be well outside the canvas.
    // Carry a visible row across, without opening a drawer or selecting it.
    let anchor: string | undefined;
    if (group && scroll.current && surface) {
      const bounds = surface.getBoundingClientRect();
      const rows = scroll.current.querySelectorAll<HTMLButtonElement>("[data-item-id]");
      anchor = Array.from(rows).find(row => {
        const rect = row.getBoundingClientRect();
        return rect.bottom > bounds.top && rect.top < bounds.bottom;
      })?.dataset.itemId;
    }
    const id = anchor ?? items[detail.start]?.id;
    if (browse && onBrowse) onBrowse(group?.type, group?.key, id);
    else onCards(group?.key, id);
  };

  // Use the same group and visible item from the panel's view switch
  // as from the Cards button below the overview.
  React.useImperativeHandle(browseGroup, () => () => {
    if (!group || !onBrowse || hidden) return false;
    openCards(true);
    return true;
  });

  const page = (key: string, count: number, size: number, label: string) => {
    const range = pageRange(count, size, pages[key] ?? 0);
    const controls = <RangePager range={range} label={label} onChange={index => {
      setPages(current => ({ ...current, [key]: index }));
      const root = scroll.current;
      const section = root?.querySelector<HTMLElement>(`[data-section="${key}"]`);
      if (root && section) {
        const surface = scrollSurface(root);
        const offset = section.getBoundingClientRect().top - surface.getBoundingClientRect().top;
        if (offset < 0) surface.scrollTop += offset - 6;
      }
    }} />;
    return { ...range, controls };
  };
  const goals = page("goals", map.goals.length, 12, "goals");
  const other = page(by, map[by].length, 24, by === "status" ? "statuses" : "holders");
  const detail = page("items", items.length, GROUP_PAGE_SIZE, "group items");
  const outside = page("outside", map.outside.length, 12, "items outside these links");

  const card = useMapCards({ model, context, selectedId, returnTarget, onSelect }, group?.type === "goal");
  const enter = (row: WorkGroup) => {
    position.current = scroll.current ? scrollSurface(scroll.current).scrollTop : 0;
    setPages(current => ({ ...current, items: 0 }));
    setOpen(row.key);
  };
  const groups = (list: WorkGroup[], range: { start: number; end: number }) => {
    // When just one or two groups fill the entire map, put actionable work
    // under their headers. Keep previews bounded even for a single huge goal.
    const preview = !map.links.length && (list.length <= 4 || (!map.goals.length && list === map.status));
    return (
      <div className={preview ? "work-map__grid work-map__lanes" : "work-map__grid"}>
        {list.slice(range.start, range.end).map(row => {
          const header = <GroupCard key={row.key} group={row} onOpen={() => enter(row)} />;
          if (!preview) return header;
          const entries = row.type === "status" ? row.items : orderedGroupItems(row).filter(item => !item.isGoal);
          return (
            <div key={row.key} className="work-map__lane">
              {header}
              {entries.slice(0, 5).map(card)}
              {entries.length > 5 ? (
                <Button size="sm" variant="ghost" aria-label={`Show all ${row.items.length.toLocaleString()} · ${row.name}`} onClick={() => enter(row)}>
                  Show all {row.items.length.toLocaleString()} <KitGlyph name="arrow-right" />
                </Button>
              ) : null}
            </div>
          );
        })}
      </div>
    );
  };

  return (
    <>
      <div hidden={hidden} className="work-map" data-testid="workgraph-overview" ref={scroll}
        role="region" aria-label="WorkGraph overview" tabIndex={-1}
        onKeyDown={leaveGroup}>
        {/* Keep the trace and page state when browsing a group, but drop
            the link rows and their keyboard targets while it is open. */}
        <WorkGraphLinks model={model} links={map.links} critical={map.critical} filterKey={filterKey}
          hidden={inCards || Boolean(group)} highlightCriticalPath={highlightCriticalPath} card={card} />
        {inCards ? null : group ? (
          <section data-section="items">
            <div className="work-map__head">
              <button type="button" ref={back} className="work-map__back" onClick={() => setOpen(null)}>
                <KitGlyph name="arrow-right" /> Overview
              </button>
              <h3 title={group.name}><span><NumberedName>{group.name}</NumberedName></span> <small>{plural(items.length, "item")}</small></h3>
              {detail.controls}
            </div>
            <div className="work-map__grid work-map__items">
              {items.slice(detail.start, detail.end).map(card)}
            </div>
          </section>
        ) : (
          <>
            {map.goals.length ? (
              <section data-section="goals">
                <div className="work-map__head">
                  <h3>Goals <small>{plural(map.goalCount, "item")}</small></h3>
                  {goals.controls}
                </div>
                {groups(map.goals, goals)}
              </section>
            ) : null}
            {map.otherCount ? (
              <section data-section={by}>
                <div className="work-map__head">
                  <h3>{map.goalCount ? "Other work" : "Work by " + by} <small>{plural(map.otherCount, "item")}</small></h3>
                  <SegmentedControl options={GROUP_OPTIONS} value={by} onChange={setBy} ariaLabel="Group work by" />
                  {other.controls}
                </div>
                {groups(map[by], other)}
              </section>
            ) : null}
            {map.outside.length ? (
              <section data-section="outside">
                <div className="work-map__head">
                  <h3>Work outside these links <small>{plural(map.outside.length, "item")}</small></h3>
                  {outside.controls}
                </div>
                <div className="work-map__grid work-map__items">
                  {map.outside.slice(outside.start, outside.end).map(card)}
                </div>
              </section>
            ) : null}
          </>
        )}
      </div>
      {hidden ? null : <div className="workgraph-graph__footer work-map__footer" onKeyDown={leaveGroup}>
        <div className="workgraph-graph__bar">
          <span className="work-map__note">
            {group ? group.name : map.links.length || map.goalCount ? "Overview" : "No visible links"}
            {" · "}{plural(group ? items.length : map.goalCount + map.otherCount, "item")}
          </span>
          <Button size="sm" data-testid="workgraph-show-diagram" onClick={() => openCards(false)}>
            <KitGlyph name="graph" /> Diagram
          </Button>
          {onBrowse && <Button size="sm" data-testid="workgraph-show-cards" onClick={() => openCards(true)}>
            <KitGlyph name="cards" /> Cards
          </Button>}
        </div>
        {footer}
      </div>}
    </>
  );
}
