import type { TimeScale } from "./time-axis";
import type { SwimlaneItem, SwimlaneLane, SwimlaneLink } from "./swimlanes";

export const MESSAGES = "__messages";
export const MIN_BAR = 4;

export interface Placed {
  item: SwimlaneItem;
  lane: string;
  /** Time, followed by coordinates in plot pixels. */
  t: number;
  x: number;
  y: number;
}

export interface MarkGroup {
  items: SwimlaneItem[];
  failed: number;
  live: number;
  /** A time bucket when the lane is too busy to separate its turns. */
  cell?: { x: number; width: number };
}

const routeColumn = (x: number) => Math.round(x / 4);

/** A few handoffs in the last minute can collide even on an otherwise
 * empty day. Only check individual paths when the total fits the plot.
 * Separate parts of the roster can use the same time column. */
export function needsMessageLane(
  links: readonly SwimlaneLink[],
  lanes: readonly SwimlaneLane[],
  scale: TimeScale,
) {
  if (!links.length) return false;
  if (links.length > Math.max(8, (scale.x1 - scale.x0) / 34)) return true;
  const rows = new Map(lanes.map((lane, i) => [lane.id, i]));
  const routes: { x: number; from: number; to: number }[] = [];
  for (const link of links) {
    const from = rows.get(link.from);
    const to = rows.get(link.to);
    if (from === undefined || to === undefined) continue;
    if (from === to) return true; // both agents are in the folded lane
    const x = scale.x(link.at);
    for (const route of routes) {
      if (Math.abs(x - route.x) >= 12) continue;
      // The renderer combines repeats of the same arrow into one count.
      if (from === route.from && to === route.to && routeColumn(x) === routeColumn(route.x)) continue;
      if (Math.min(from, to) <= Math.max(route.from, route.to)
        && Math.max(from, to) >= Math.min(route.from, route.to)) return true;
    }
    routes.push({ x, from, to });
  }
  return false;
}

/** Keep the full ordered list for navigation. Paint a single mark where
 * the scale cannot separate several items, and let a selection step
 * through its members. Only short turns are binned. Long turns retain
 * their actual start, duration and tool ticks. */
export function groupLaneMarks(
  placed: readonly Placed[],
  byLane: ReadonlyMap<string, readonly Placed[]>,
  folded: ReadonlySet<string>,
  scale: TimeScale,
  now: number,
  combineTurns = false,
) {
  const width = Math.max(1, scale.x1 - scale.x0);
  const cellWidth = width / Math.max(1, Math.floor(width / 10));
  const busy = new Set(folded);
  for (const [lane, entries] of byLane) {
    if (entries.length * 18 > width) busy.add(lane);
  }
  const painted: Placed[] = [];
  const columns = new Map<string, MarkGroup>();
  const groups = new Map<string, MarkGroup>();
  for (const entry of placed) {
    const { item, lane, x, y } = entry;
    let key: string;
    let cell: MarkGroup["cell"];
    const column = Math.max(0, Math.min(Math.round(width / cellWidth) - 1, Math.floor((Math.round(x) - scale.x0) / cellWidth)));
    const left = Math.round(scale.x0 + column * cellWidth);
    const right = Math.round(scale.x0 + (column + 1) * cellWidth);
    if (item.kind === "span") {
      // Only a group-aware drawer can offer all outcomes in one hit
      // target. Other chart users keep separate failure marks.
      const state = combineTurns ? "" : item.span.state;
      const end = scale.x(item.span.end ?? Math.min(now, scale.end));
      if (busy.has(lane) && (folded.has(lane) || end - x < cellWidth)) {
        cell = { x: left + 1, width: right - left - 2 };
        key = `s/${y}/${column}/${state}`;
      } else {
        key = `t/${y}/${Math.round(x)}/${Math.round(Math.max(x + MIN_BAR, end))}/${state}`;
      }
    } else if (item.kind === "link") {
      if (lane === MESSAGES) {
        key = `m/${column}`;
        cell = { x: left + 1, width: right - left - 2 };
      } else {
        key = JSON.stringify([item.link.from, item.link.to, routeColumn(x)]);
      }
    } else {
      key = `${item.kind}/${y}/${Math.round(x / 8)}/${item.mark.shape}/${item.mark.tone}`;
    }
    let group = columns.get(key);
    if (!group) {
      group = { items: [], cell, failed: 0, live: 0 };
      columns.set(key, group);
      painted.push(entry);
    }
    group.items.push(item);
    if (item.kind === "span") {
      if (item.span.state === "failed") group.failed++;
      if (item.span.state === "live") group.live++;
    }
    groups.set(item.id, group);
  }
  return { painted, groups };
}

/** A tick needs ink on both sides. Several tool calls in a fraction of a
 * pixel must never punch a hole through a short turn. */
export function toolTickXs(ticks: readonly number[] | undefined, scale: TimeScale, start: number, end: number) {
  if (!ticks?.length || end - start < 9) return [];
  const result: number[] = [];
  let previous = start - 1;
  for (const t of ticks) {
    const x = Math.floor(scale.x(t)) + 0.5;
    if (x - previous < 4 || x < start + 3 || x > end - 3) continue;
    result.push(x);
    previous = x;
  }
  return result;
}
