import React from "react";
import { AgentAvatar, Button, IconButton, KitGlyph, humanizeEnum, joinMeta, plural, useAgentDirectory } from "../../../packages/console-components/src/panel-kit";
import { PageControls } from "../../../packages/console-components/src/panel-kit/page-controls";
import { NumberedName } from "../../../packages/console-components/src/panel-kit/numbered-name";
import { SearchPicker } from "../../../packages/console-components/src/panel-kit/search-picker";
import {
  CARD_GROUPS, CARD_ORDERS, CARD_SIZES, GROUP_ORDERS, groupWorkCards, orderWorkCards, workCardRows,
  type CardGrouping, type CardOrder, type CardSize, type GroupOrder, type WorkCardGroup, type WorkCardRow,
} from "../lib/workgraph-cards";
import { isWorkGraphTerminal, workGraphAge, workGraphStatusWord, type WorkGraphModel } from "../lib/workgraph-layout";
import { workStateLabel } from "../lib/workgraph-overview";
import { WorkCardList, type CardBookmark, type CardListHandle } from "./WorkCardList";

export interface CardOptions {
  by: CardGrouping;
  order: CardOrder;
  groupOrder: GroupOrder;
  size: CardSize;
  group?: string;
  // A holder or status opened under Graph's Other work excludes goals.
  outsideGoals?: boolean;
}
export interface CardView {
  options: CardOptions;
  change: (patch: Partial<CardOptions>) => void;
  bookmark: React.MutableRefObject<CardBookmark | null>;
}

export const DEFAULT_CARD_OPTIONS: CardOptions = { by: "holder", order: "attention", groupOrder: "size", size: 25 };

function Choice<T extends string | number>({ label, caption, testId, options, value, onChange, hint }: {
  label: string;
  caption?: string;
  testId: string;
  options: Record<T, string>;
  value: T;
  onChange: (choice: T) => void;
  hint?: string;
}) {
  const values = Object.keys(options) as T[];
  const word = (key: T) => typeof value === "number" ? `${key}% · ${options[key]}` : options[key];
  return (
    <label className="work-cards__choice" title={hint ?? label}>
      {caption && <span>{caption}</span>}
      <strong>{word(value)}</strong>
      <KitGlyph name="chevron" />
      <select aria-label={label} data-testid={testId} value={value}
        onChange={event => onChange((typeof value === "number" ? Number(event.target.value) : event.target.value) as T)}>
        {values.map(key => <option value={key} key={key}>{word(key)}</option>)}
      </select>
    </label>
  );
}

const Group = React.memo(function Group({ group, by, max }: { group: WorkCardGroup; by: CardGrouping; max: number }) {
  const { counts, name, rows } = group;
  const blocked = counts.get("blocked");
  const failed = counts.get("failed");
  const reclaim = counts.get("reclaim");
  const ready = counts.get("ready");
  const attention = blocked ? "blocked" : failed ? "failed" : reclaim ? "reclaim" : ready ? "ready" : null;
  const parts = [...counts].map(([state, count]) => `${count.toLocaleString()} ${workStateLabel(state).toLowerCase()}`);
  const summary = joinMeta(name, group.detail, ...parts);
  return (
    <span className="work-cards__load" title={summary}>
      {by === "holder" ? group.key === "holder:" ? <KitGlyph name="person" /> : <AgentAvatar name={name} size={18} />
        : by === "goal" ? <KitGlyph name="flag" />
        : by === "status" ? <span className="work-cards__mark" data-state={rows[0].state} /> : null}
      <span className="work-cards__group-name">
        {name}
        {group.detail && <small>{group.detail}</small>}
      </span>
      {attention && by !== "status" ? (
        <span className="work-cards__signal" data-state={attention}>{blocked || failed || reclaim || ready} {attention}</span>
      ) : null}
      <span className="work-cards__track" aria-hidden="true">
        <span style={{ width: `${100 * rows.length / max}%` }}>
          {[...counts].map(([state, count]) => (
            <span data-state={state} key={state} style={{ flex: count }} />
          ))}
        </span>
      </span>
      <strong>{rows.length.toLocaleString()}</strong>
    </span>
  );
});

const Task = React.memo(function Task({ row, size, model, now, order }: {
  row: WorkCardRow; size: CardSize; model: WorkGraphModel; now: number; order: CardOrder;
}) {
  const { entry, holder, blocking, state } = row;
  const { item } = entry;
  const label = state === "other" ? workGraphStatusWord(entry.status) : workStateLabel(state);
  const goal = entry.goalId && !entry.isGoal ? model.items.get(entry.goalId)?.title : undefined;
  const updated = order === "updated" && Number.isFinite(Date.parse(item.updated_at ?? ""));
  const stamp = updated ? item.updated_at : item.created_at;
  const age = workGraphAge(stamp, now);
  const waits = isWorkGraphTerminal(entry.status) ? 0 : entry.unresolvedBlockerIds.length;
  const priority = item.priority && (item.priority !== "medium" || order === "priority") ? humanizeEnum(item.priority) : null;
  const labels = item.labels ?? [];
  return (
    <>
      <span className="work-cards__title">
        {entry.isGoal ? <KitGlyph name="flag" /> : null}
        <span>{entry.title}</span>
      </span>
      <span className="work-cards__facts">
        <span data-state={state} className="work-cards__status"><span className="work-cards__mark" />{label}</span>
        <span className="work-cards__meta">
          <span className="work-cards__owner" title={holder.name}><NumberedName>{holder.name}</NumberedName></span>
          {priority ? <span className="work-cards__priority">{priority} priority</span> : null}
          {blocking ? <span className="work-cards__impact">Blocks {blocking}</span> : null}
          {waits ? <span className="work-cards__impact">Waiting on {waits}</span> : entry.waitsUnseen ? <span>Waiting on unseen work</span> : null}
          {goal ? <span className="work-cards__goal" title={goal}><KitGlyph name="flag" /><NumberedName>{goal}</NumberedName></span> : null}
          {size !== 100 && !goal && labels[0] && <span className="work-cards__tag">{labels[0]}</span>}
        </span>
      </span>
      {age && <time className="work-cards__age" dateTime={stamp} title={`${updated ? "Updated" : "Created"} ${stamp}`}>{age}</time>}
      {size === 100 && item.description && <span className="work-cards__description">{item.description}</span>}
      {size === 100 && labels.length > 0 && (
        <span className="work-cards__labels">
          {labels.slice(0, 4).map((text, index) => <span key={index}>{text}</span>)}
          {labels.length > 4 && <span>+{labels.length - 4}</span>}
        </span>
      )}
    </>
  );
});

function step(size: CardSize, increase: boolean): CardSize {
  return increase ? size === 25 ? 50 : 100 : size === 100 ? 50 : 25;
}

export function useWorkCardData(model: WorkGraphModel, visible?: ReadonlySet<string>,
  context?: ReadonlySet<string>, options?: CardOptions) {
  const { by, order, groupOrder, group: key } = options ?? DEFAULT_CARD_OPTIONS;
  const directory = useAgentDirectory();
  const rows = React.useMemo(() => visible ? workCardRows(model, visible, context, directory) : [],
    [model, directory, visible, context]);
  const outsideGoals = Boolean(key && options?.outsideGoals);
  const scope = React.useMemo(() => outsideGoals ? rows.filter(row => !row.entry.goalId) : rows, [rows, outsideGoals]);
  const groups = React.useMemo(() => groupWorkCards(model, scope, by, groupOrder), [model, scope, by, groupOrder]);
  const group = groups.find(candidate => candidate.key === key);
  const source = group?.rows ?? rows;
  const cards = React.useMemo(() => orderWorkCards(source, order), [source, order]);
  const largest = React.useMemo(() => groups.reduce((max, row) => Math.max(max, row.rows.length), 1), [groups]);
  return { rows, groups, group, cards, largest, restricted: scope.length < rows.length };
}

export function CardNavigation({ cards, index, onChange, onShowAll }: {
  cards: WorkCardRow[]; index: number; onChange: (id: string) => void; onShowAll?: () => void;
}) {
  if (index < 0) return (
    <div className="work-cards__nav" data-testid="workgraph-card-outside">
      {onShowAll ? <>Outside this group <Button size="sm" onClick={onShowAll}>Show all cards</Button></> : "Outside current results"}
    </div>
  );
  if (cards.length < 2) return null;
  return (
    <div className="work-cards__nav" data-testid="workgraph-card-navigation">
      <PageControls label="work item" index={index} total={cards.length} onChange={next => onChange(cards[next].key)}>
        {index + 1} of {cards.length.toLocaleString()}
      </PageControls>
    </div>
  );
}

export function WorkGraphCards({
  model, data, view, filterKey, selectedId, onSelect, onGraph, now, listRef, footer,
}: {
  model: WorkGraphModel;
  data: ReturnType<typeof useWorkCardData>;
  view: CardView;
  filterKey: string;
  selectedId?: string;
  onSelect?: (id: string | null) => void;
  onGraph: () => void;
  now: number;
  listRef: React.RefObject<CardListHandle | null>;
  footer?: React.ReactNode;
}) {
  const { change, options, bookmark } = view;
  const { by, order, groupOrder, size } = options;
  const root = React.useRef<HTMLDivElement>(null);
  const groupRef = React.useRef<CardListHandle>(null);
  const { rows, groups, group, cards, largest, restricted } = data;
  const grouped = groups.length > 1;
  const rankGroups = grouped && (by === "holder" || by === "goal");
  const focusGroups = () => {
    const node = root.current;
    if (node?.querySelector<HTMLElement>(".work-cards__groups")?.clientWidth) groupRef.current?.focus();
    else (node?.querySelector<HTMLElement>(".work-cards__picker")
      ?? node?.querySelector<HTMLElement>(".work-cards__group-by select"))?.focus({ preventScroll: true });
  };
  const showGroup = (key?: string) => {
    if (selectedId) onSelect?.(null);
    change({ group: key || undefined });
  };
  React.useLayoutEffect(() => {
    if (options.group && !group) change({ group: undefined });
  }, [options.group, group]);
  const choose = (key: string) => showGroup(key === group?.key ? undefined : key);
  const title = group?.name ?? (groups.length === 1 ? groups[0].name : "All work");
  const total = cards.length.toLocaleString();
  const noun = by === "holder" || by === "goal" ? by : "group";
  const picker = grouped && (
    <SearchPicker noun={noun} label={`Find a ${noun}`} className="work-cards__picker"
      caption={title} value={group?.key ?? ""} testId="workgraph-card-jump" searchIcon={groups.length > 20}
      reset={{ key: "", label: "All work", count: rows.length }}
      choices={() => groups.map(({ key, name, detail, rows }) => ({
        key, label: name, detail, count: rows.length, search: `${name} ${key}`.toLowerCase(),
      }))}
      onChange={showGroup} />
  );

  // Only modified wheel gestures adjust density. A continuous trackpad
  // gesture should cross a level deliberately, not jump straight to the end.
  const zoom = React.useRef({ size, change });
  zoom.current = { size, change };
  React.useEffect(() => {
    const node = root.current;
    if (!node) return;
    let last = -Infinity;
    const wheel = (event: WheelEvent) => {
      if (!(event.metaKey || event.ctrlKey) || !event.deltaY) return;
      event.preventDefault();
      if (event.timeStamp - last < 140) return;
      last = event.timeStamp;
      const { size, change } = zoom.current;
      change({ size: step(size, event.deltaY < 0) });
    };
    node.addEventListener("wheel", wheel, { passive: false });
    return () => node.removeEventListener("wheel", wheel);
  }, []);

  return (
    <>
      <div className="work-cards" data-testid="workgraph-cards" data-size={size} data-by={by} data-grouped={grouped}
        ref={root} onKeyDown={event => {
          if (event.altKey || event.ctrlKey || event.metaKey || event.defaultPrevented || event.nativeEvent.isComposing
            || event.target instanceof HTMLSelectElement || event.target instanceof HTMLInputElement) return;
          if (event.key === "Escape" && group && !selectedId) {
            focusGroups();
            showGroup();
          } else if (event.key === "-" || event.key === "+" || event.key === "=") change({ size: step(size, event.key !== "-") });
          else if (event.key === "0") change({ size: 100 });
          else return;
          event.preventDefault();
          event.stopPropagation();
        }}>
        <div className="work-cards__tools">
          <div className="work-cards__group-by">
            <Choice label="Group cards by" caption="Group by" testId="workgraph-card-by"
              options={CARD_GROUPS} value={by} onChange={by => change({ by, group: undefined })} />
            {rankGroups ? (
              <Choice label="Sort groups by" testId="workgraph-group-order" options={GROUP_ORDERS} value={groupOrder}
                onChange={groupOrder => change({ groupOrder })} />
            ) : grouped ? <span className="work-cards__group-count">{plural(groups.length, "group")}</span> : null}
          </div>
          <div className="work-cards__scope">
            {picker}
            {!grouped && <strong>{title}</strong>}
            <span className="work-cards__total" aria-live="polite">{total}</span>
            {rankGroups && !group && <span className="work-cards__group-count">· {plural(groups.length, "group")}</span>}
            {group && restricted && (
              <Button size="sm" data-testid="workgraph-card-outside-goals" title="Include work in goals"
                aria-label="Include work in goals" onClick={() => change({ outsideGoals: false })}>
                No goal <KitGlyph name="close" />
              </Button>
            )}
            {group && <IconButton label="Show all cards" glyph="close" size="sm" data-testid="workgraph-card-clear"
              onClick={() => { focusGroups(); showGroup(); }} />}
          </div>
          <Choice label="Sort cards by" caption="Sort" testId="workgraph-card-order" options={CARD_ORDERS}
            value={order} onChange={order => change({ order })}
            hint={order === "attention" ? "Blocked, failed, ready to reclaim and ready first, then other work" : undefined} />
        </div>
        {grouped && (
          <WorkCardList items={groups} label="Card groups" name="groups" height={40}
            scope={JSON.stringify([by, groupOrder, filterKey])} density={by} current={group?.key} apiRef={groupRef}
            onChoose={row => choose(row.key)} onAcross={() => listRef.current?.focus()}
            render={group => <Group group={group} by={by} max={largest} />} />
        )}
        <WorkCardList items={cards} label={`Work items in ${title}`} name="items" current={selectedId}
          height={size === 25 ? 54 : size === 50 ? 96 : 158}
          minWidth={size === 25 ? undefined : size === 50 ? 276 : 420}
          scope={JSON.stringify([group?.key, restricted, order, filterKey])} density={String(size)}
          apiRef={listRef} bookmark={bookmark}
          onChoose={row => onSelect?.(row.key === selectedId ? null : row.key)}
          onAcross={grouped ? focusGroups : undefined}
          render={row => <Task row={row} model={model} size={size} now={now} order={order} />} />
      </div>
      <div className="workgraph-graph__footer is-canvas work-cards__footer">
        <div className="workgraph-graph__bar">
          <div className="workgraph-graph__zoom" role="group" aria-label="Card size">
            <IconButton label="Zoom out" glyph="zoom-out" size="sm" data-testid="workgraph-graph-zoom:out"
              aria-disabled={size === 25} onClick={() => change({ size: step(size, false) })} />
            <Choice label="Card size" testId="workgraph-card-size" options={CARD_SIZES} value={size}
              onChange={size => change({ size })} />
            <IconButton label="Zoom in" glyph="zoom-in" size="sm" data-testid="workgraph-graph-zoom:in"
              aria-disabled={size === 100} onClick={() => change({ size: step(size, true) })} />
          </div>
          <Button size="sm" data-testid="workgraph-show-overview" onClick={onGraph}>
            <KitGlyph name="graph" /> Graph
          </Button>
          <span className="work-cards__help">↑ ↓ Navigate · Enter to open</span>
        </div>
        {footer}
      </div>
    </>
  );
}
