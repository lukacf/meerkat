/** Individual markers occupy [start, end). Reserve one control at each
 * edge where the rail continues. Keep the newest window at the live
 * edge and move through older history in overlapping half-page steps,
 * so the targets stay put during small scrolls. */
export function turnRailRange(count: number, latestStart: number, visible: readonly number[]) {
  const newest = { start: latestStart, end: count };
  const first = visible[0] ?? count;
  const capacity = count - latestStart + 1;
  if (!latestStart || first >= latestStart || capacity <= 2) return newest;

  const last = visible[visible.length - 1]!;
  if (last < capacity - 1 || first === 0) return { start: 0, end: capacity - 1 };
  const width = capacity - 2;
  const step = Math.max(1, Math.floor(width / 2));
  const snapped = Math.floor(first / step) * step - Math.floor(step / 2);
  // A short pane may fit fewer markers than the visible turns. Keep
  // the first visible turn in that case, and the full range otherwise.
  const start = Math.min(first, Math.max(1, snapped, last + 1 - width));
  return { start, end: start + width };
}
