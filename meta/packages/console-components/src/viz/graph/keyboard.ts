// Keyboard movement and reading order for the graph (design spec A3.9): one
// tab stop, arrow keys to the nearest node that way, Home and End to the
// first and the last node.

import type { LayoutBounds } from "../layout/types";
import type { VizNodeBox } from "./types";

const ARROWS: ReadonlyMap<string, readonly [number, number]> = new Map([
  ["ArrowRight", [1, 0]],
  ["ArrowLeft", [-1, 0]],
  ["ArrowDown", [0, 1]],
  ["ArrowUp", [0, -1]],
]);

export function isNavigationKey(key: string): boolean {
  return ARROWS.has(key) || key === "Home" || key === "End";
}

/**
 * Reading order: rows top to bottom (left to right in a row) for
 * marks and grids, columns left to right for dependency ranks.
 */
export function readingOrder(boxes: Iterable<VizNodeBox>, columns: boolean): VizNodeBox[] {
  const list = [...boxes];
  const tolerance = 8;
  list.sort((a, b) => {
    if (columns) {
      if (Math.abs(a.x - b.x) > tolerance) return a.x - b.x;
      return a.y - b.y;
    }
    if (Math.abs(a.y - b.y) > tolerance) return a.y - b.y;
    return a.x - b.x;
  });
  return list;
}

/** When tabbing back to a map that was scrolled with the mouse, resume
 * at the previous card if still visible, else at a card on this screen. */
export function visibleTabStop(
  order: readonly VizNodeBox[],
  preferred: string | null,
  view: LayoutBounds,
): string | null {
  let first: string | undefined;
  let partial: string | undefined;
  for (const box of order) {
    const dx = Math.min(box.x - view.x, view.x + view.w - box.x);
    const dy = Math.min(box.y - view.y, view.y + view.h - box.y);
    if (dx <= -box.w / 2 || dy <= -box.h / 2) continue;
    if (dx >= 0 && dy >= 0 && box.id === preferred) return preferred;
    if (dx >= box.w / 2 && dy >= box.h / 2) first ??= box.id;
    partial ??= box.id;
  }
  return first ?? partial ?? preferred;
}

/**
 * Where a key moves focus: an arrow goes to the nearest node ahead of the
 * current one, weighing distance across the arrow double so a press keeps to
 * its row or column; Home and End go to the first and the last node. Null
 * when no node lies that way. A page key targets a point further ahead
 * on the same axis, in world coordinates.
 */
export function nodeToward(
  boxes: ReadonlyMap<string, VizNodeBox>,
  fromId: string | null,
  key: string,
  columns = false,
  distance = 0,
): string | null {
  if (key === "Home" || key === "End") {
    const order = readingOrder(boxes.values(), columns);
    const target = key === "Home" ? order[0] : order[order.length - 1];
    return target ? target.id : null;
  }
  const step = ARROWS.get(key);
  const from = step && fromId ? boxes.get(fromId) : undefined;
  if (!step || !from) return null;
  const [ux, uy] = step;
  let bestId: string | null = null;
  let bestScore = Infinity;
  for (const box of boxes.values()) {
    if (box.id === from.id) continue;
    const dx = box.x - from.x;
    const dy = box.y - from.y;
    const ahead = dx * ux + dy * uy;
    if (ahead < 1) continue;
    const score = Math.abs(ahead - distance) + 2 * Math.abs(dx * uy - dy * ux);
    if (score < bestScore) {
      bestScore = score;
      bestId = box.id;
    }
  }
  return bestId;
}
