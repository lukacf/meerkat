import React from "react";
import { Count } from "../../../packages/console-components/src/panel-kit";
import { VirtualRows, type VirtualRowsApi } from "../../../packages/console-components/src/panel-kit/virtual-rows";

interface Member {
  agent: { member_id: string };
  bucket: string;
  retired: boolean;
}

interface Band<T extends Member> {
  key: string;
  start: number;
  members: T[];
  heading?: { label: string; count: number };
}

/** A row of cards shares one measured height, including the group heading
 * on its first row. No spacer is needed inside the grid. The list is the
 * same window with a single member per row, in the original order. */
function rosterBands<T extends Member>(
  rows: T[], buckets: readonly { bucket: string }[], columns: number, cards: boolean,
): Band<T>[] {
  if (!cards) return rows.map((row, start) => ({ key: row.agent.member_id, start, members: [row] }));
  const groups = new Map<string, T[]>();
  const retired: T[] = [];
  for (const row of rows) {
    if (row.retired) retired.push(row);
    else {
      const group = groups.get(row.bucket);
      if (group) group.push(row);
      else groups.set(row.bucket, [row]);
    }
  }
  const bands: Band<T>[] = [];
  let start = 0;
  function add(label: string, entries: T[] | undefined) {
    if (!entries) return;
    for (let i = 0; i < entries.length; i += columns) {
      const members = entries.slice(i, i + columns);
      bands.push({
        key: members[0].agent.member_id,
        start,
        members,
        heading: i === 0 ? { label, count: entries.length } : undefined,
      });
      start += members.length;
    }
  }
  for (const { bucket } of buckets) add(bucket, groups.get(bucket));
  add("Retired", retired);
  return bands;
}

function focusTitle(cell: HTMLElement, reveal = true) {
  const title = cell.querySelector<HTMLButtonElement>(".cc-entity__hit");
  if (!title) return;
  title.focus({ preventScroll: true });
  if (reveal) cell.scrollIntoView?.({ block: "nearest", inline: "nearest" });
}

function estimateBand<T extends Member>(band: Band<T>) {
  return 132 + (band.heading ? 32 : 0);
}

const estimateList = () => 48;

export function RosterWindow<T extends Member>({
  rows, buckets, cards, display, filterKey, render, selected, drawer,
}: {
  rows: T[];
  buckets: readonly { bucket: string }[];
  cards: boolean;
  display: string;
  filterKey: string;
  render: (row: T) => React.ReactNode;
  selected: string | null;
  drawer: boolean;
}) {
  const scroll = React.useRef<HTMLDivElement>(null);
  const api = React.useRef<VirtualRowsApi>(null);
  const requested = React.useRef<string | null>(null);
  const focused = React.useRef<string | null>(null);
  const atEnd = React.useRef(false);
  const anchor = React.useRef<string | null>(null);
  const [across, setAcross] = React.useState(1);
  const columns = cards ? across : 1;
  React.useLayoutEffect(() => {
    const node = scroll.current;
    if (!node || !cards || typeof ResizeObserver === "undefined") return;
    // The drawer can change the grid width without resizing the panel.
    // The content box excludes the scroll bar and the grid's padding.
    const observer = new ResizeObserver(([entry]) => {
      const width = entry.contentRect.width;
      if (width > 0) setAcross(Math.max(1, Math.floor((width + 12) / (240 + 12))));
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, [cards]);

  const bands = React.useMemo(() => rosterBands(rows, buckets, columns, cards), [rows, buckets, columns, cards]);
  const positions = React.useMemo(() => bands.flatMap((band, row) =>
    band.members.map((member, column) => ({ id: member.agent.member_id, row, column }))), [bands]);

  const previous = React.useRef({ filterKey, columns, cards, selected, drawer });
  React.useLayoutEffect(() => {
    const old = previous.current;
    previous.current = { filterKey, columns, cards, selected, drawer };
    const list = scroll.current;
    if (!list) return;
    if (old.filterKey !== filterKey) {
      if (anchor.current) list.scrollTop = 0;
      anchor.current = null;
      requested.current = null;
      focused.current = null;
      atEnd.current = false;
      return;
    }
    const closed = old.drawer && !drawer;
    const changed = old.columns !== columns || old.cards !== cards;
    if (!closed && !changed) return;
    // A card can move to a different grid row (a different DOM parent)
    // after the drawer closes. Remember its identity through both commits.
    const active = list.ownerDocument.activeElement;
    const restore = !drawer && (active === list.ownerDocument.body || list.contains(active))
      ? (closed ? old.selected : null) ?? focused.current : null;
    const id = restore ?? selected ?? (atEnd.current ? positions.at(-1)?.id : anchor.current);
    if (!id) return;
    const index = positions.findIndex(p => p.id === id);
    if (index < 0) return;
    const target = list.querySelector<HTMLElement>(`[data-roster-index="${index}"]`);
    if (changed || !target) api.current?.scrollToIndex(positions[index].row, restore || selected ? "center" : "start");
    if (restore) {
      focused.current = restore;
      if (target) focusTitle(target);
      else requested.current = id;
    }
  }, [filterKey, columns, cards, selected, drawer, positions]);

  const navigate = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (event.defaultPrevented || event.altKey || event.metaKey || event.ctrlKey || event.shiftKey) return;
    const title = (event.target as Element).closest(".cc-entity__hit");
    const cell = title?.closest<HTMLElement>("[data-roster-index]");
    if (!cell) return;
    const index = Number(cell.dataset.rosterIndex);
    const current = positions[index];
    if (!current) return;
    let next = index;
    switch (event.key) {
      case "Home": next = 0; break;
      case "End": next = positions.length - 1; break;
      case "ArrowRight": if (!cards) return; next++; break;
      case "ArrowLeft": if (!cards) return; next--; break;
      case "ArrowDown":
      case "ArrowUp": {
        const band = bands[current.row + (event.key === "ArrowDown" ? 1 : -1)];
        if (band) next = band.start + Math.min(current.column, band.members.length - 1);
        break;
      }
      default: return;
    }
    event.preventDefault();
    if (next === index || !positions[next]) return;
    const target = event.currentTarget.querySelector<HTMLElement>(`[data-roster-index="${next}"]`);
    if (target) focusTitle(target);
    else {
      requested.current = positions[next].id;
      api.current?.scrollToIndex(positions[next].row, "center");
    }
  };

  const cell = (band: Band<T>, member: T, offset: number, row: number) => (
    <div
      key={`member:${member.agent.member_id}`}
      ref={cell => {
        if (cell && requested.current === member.agent.member_id) {
          requested.current = null;
          // VirtualRows keeps the destination centered as newly mounted
          // cards are measured. A second scroll would cancel that jump.
          focusTitle(cell, false);
        }
      }}
      className={cards ? "roster__cell" : undefined}
      style={cards ? { gridRow: row, gridColumn: offset + 1 } : undefined}
      role={cards ? "group" : "listitem"}
      aria-label={cards ? `${member.retired ? "Retired" : member.bucket}, ${band.start + offset + 1} of ${rows.length}` : undefined}
      aria-posinset={cards ? undefined : band.start + offset + 1}
      aria-setsize={cards ? undefined : rows.length}
      data-roster-index={band.start + offset}
    >
      {render(member)}
    </div>
  );

  // Keep cards keyed under one parent. Removing a member can change every
  // subsequent band without changing the identity of any remaining card.
  const grid = (visible: Band<T>[], measure: (key: string) => React.RefCallback<HTMLElement>) => {
    const cells: React.ReactNode[] = [];
    let row = 1;
    for (const band of visible) {
      const first = row;
      if (band.heading) {
        cells.push(
          <div key={`heading:${band.key}`} className="roster__group-head" data-first={band.start === 0 || undefined} role="heading" aria-level={3}
            style={{ gridRow: row }}>
            {band.heading.label} <Count value={band.heading.count} />
          </div>,
        );
        row++;
      }
      // An empty grid item stretches over the cards and optional heading
      // to measure their combined height without wrapping the cards.
      cells.push(
        <div key={`measure:${band.key}`} ref={measure(band.key)} aria-hidden="true"
          style={{ gridRow: `${first} / ${row + 1}`, gridColumn: "1 / -1", pointerEvents: "none" }} />,
      );
      band.members.forEach((member, offset) => cells.push(cell(band, member, offset, row)));
      row++;
    }
    return cells;
  };

  return (
    <div
      ref={scroll}
      className={cards ? "roster__cards" : "roster__list"}
      data-testid={cards ? "roster-cards" : "roster-list"}
      data-windowed={rows.length > 48 || undefined}
      aria-label="Agents"
      role={cards ? "region" : "list"}
      onKeyDown={navigate}
      onFocusCapture={event => {
        const cell = event.target.closest<HTMLElement>("[data-roster-index]");
        focused.current = cell ? positions[Number(cell.dataset.rosterIndex)]?.id ?? null : null;
      }}
      onBlurCapture={event => {
        const view = event.currentTarget.ownerDocument.defaultView;
        if (event.relatedTarget && view && (!(event.relatedTarget instanceof view.Node) || !event.currentTarget.contains(event.relatedTarget))) {
          focused.current = null;
        }
      }}
      onScroll={event => {
        const top = event.currentTarget.scrollTop;
        atEnd.current = top > 0 && top + event.currentTarget.clientHeight >= event.currentTarget.scrollHeight - 2;
        const row = api.current?.indexAt(top) ?? 0;
        anchor.current = top > 0 ? bands[row]?.key ?? null : null;
      }}
    >
      <VirtualRows
        scrollRef={scroll} apiRef={api} items={bands} density={`${display}/${cards}/${columns}`}
        estimate={cards ? estimateBand : estimateList}
        initialRows={cards ? 8 : 24} overscanPx={cards ? 320 : 420}
      >
        {({ start, end, padTop, padBottom, minHeight, measureRef }) => (
          <div role="presentation" style={{ minHeight }}>
            <div style={{ height: padTop }} aria-hidden="true" />
            {cards ? (
              <div role="presentation" className="roster__grid"
                style={{ gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))` }}>
                {grid(bands.slice(start, end), measureRef)}
              </div>
            ) : bands.slice(start, end).map(band => (
              <div key={band.key} ref={measureRef(band.key)} role="presentation" className="roster__band">
                <div role="presentation">{cell(band, band.members[0], 0, 0)}</div>
              </div>
            ))}
            <div style={{ height: padBottom }} aria-hidden="true" />
          </div>
        )}
      </VirtualRows>
    </div>
  );
}
