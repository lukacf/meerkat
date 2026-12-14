// Edge geometry: straight lines between mark centres (offset among parallel
// edges), routed cubics in the layered layout, the point and tangent at any
// t for particles, chevrons and midpoint marks.

import type { EdgeRoute, LayoutBounds, LayoutPoint } from "../layout/types";
import type { VizNodeBox } from "./types";

export interface EdgeShape {
  /** Cubic control points; a straight edge has c1 and c2 on the line. */
  points: EdgeRoute;
  straight: boolean;
}

function lerp(a: LayoutPoint, b: LayoutPoint, t: number): LayoutPoint {
  return { x: a.x + (b.x - a.x) * t, y: a.y + (b.y - a.y) * t };
}

/** The shape of an edge: its route when the layout routed it, else centre to centre. */
export function edgeShape(from: VizNodeBox, to: VizNodeBox, route?: EdgeRoute): EdgeShape {
  if (route) return { points: route, straight: false };
  const a = { x: from.x, y: from.y };
  const b = { x: to.x, y: to.y };
  return { points: [a, lerp(a, b, 1 / 3), lerp(a, b, 2 / 3), b], straight: true };
}

/** A cubic stays within the bounds of its control points. Split long
 * curves that might skirt the viewport to reject whole fans of offscreen
 * links. Conservative at the limit: never drop a visible segment, even
 * with both endpoints outside or a curve that doubles back. */
export function edgeInWindow(shape: EdgeShape, window: LayoutBounds): boolean {
  const { x, y, w, h } = window;
  const [a, b, c, d] = shape.points;
  return overlaps(a, b, c, d, 0);

  function overlaps(p0: LayoutPoint, p1: LayoutPoint, p2: LayoutPoint, p3: LayoutPoint, depth: number): boolean {
    const left = Math.min(p0.x, p1.x, p2.x, p3.x);
    const top = Math.min(p0.y, p1.y, p2.y, p3.y);
    const right = Math.max(p0.x, p1.x, p2.x, p3.x);
    const bottom = Math.max(p0.y, p1.y, p2.y, p3.y);
    if (left > x + w || top > y + h || right < x || bottom < y) return false;
    if (depth >= 5 || (right - left <= w / 2 && bottom - top <= h / 2)
      || (p0.x >= x && p0.x <= x + w && p0.y >= y && p0.y <= y + h)
      || (p3.x >= x && p3.x <= x + w && p3.y >= y && p3.y <= y + h)) return true;
    const ab = lerp(p0, p1, 0.5);
    const bc = lerp(p1, p2, 0.5);
    const cd = lerp(p2, p3, 0.5);
    const abc = lerp(ab, bc, 0.5);
    const bcd = lerp(bc, cd, 0.5);
    const mid = lerp(abc, bcd, 0.5);
    return overlaps(p0, ab, abc, mid, depth + 1) || overlaps(mid, bcd, cd, p3, depth + 1);
  }
}

export function pointAt(shape: EdgeShape, t: number): LayoutPoint {
  const [p0, p1, p2, p3] = shape.points;
  if (shape.straight) return lerp(p0, p3, t);
  const u = 1 - t;
  return {
    x: u * u * u * p0.x + 3 * u * u * t * p1.x + 3 * u * t * t * p2.x + t * t * t * p3.x,
    y: u * u * u * p0.y + 3 * u * u * t * p1.y + 3 * u * t * t * p2.y + t * t * t * p3.y,
  };
}

/** The direction of travel at t, in radians. */
export function angleAt(shape: EdgeShape, t: number): number {
  const [p0, p1, p2, p3] = shape.points;
  if (shape.straight) return Math.atan2(p3.y - p0.y, p3.x - p0.x);
  const u = 1 - t;
  const dx = 3 * u * u * (p1.x - p0.x) + 6 * u * t * (p2.x - p1.x) + 3 * t * t * (p3.x - p2.x);
  const dy = 3 * u * u * (p1.y - p0.y) + 6 * u * t * (p2.y - p1.y) + 3 * t * t * (p3.y - p2.y);
  if (dx === 0 && dy === 0) return Math.atan2(p3.y - p0.y, p3.x - p0.x);
  return Math.atan2(dy, dx);
}

/** The path data: "M x y L x y" for straight edges, a cubic otherwise. */
export function edgePath(shape: EdgeShape): string {
  const [p0, p1, p2, p3] = shape.points;
  if (shape.straight) return `M${r(p0.x)} ${r(p0.y)}L${r(p3.x)} ${r(p3.y)}`;
  return `M${r(p0.x)} ${r(p0.y)}C${r(p1.x)} ${r(p1.y)} ${r(p2.x)} ${r(p2.y)} ${r(p3.x)} ${r(p3.y)}`;
}

/** Arc length, approximated in 12 steps (curves) or exact (lines). */
export function edgeLength(shape: EdgeShape): number {
  if (shape.straight) {
    const [p0, , , p3] = shape.points;
    return Math.hypot(p3.x - p0.x, p3.y - p0.y);
  }
  let length = 0;
  let previous = pointAt(shape, 0);
  for (let i = 1; i <= 12; i += 1) {
    const next = pointAt(shape, i / 12);
    length += Math.hypot(next.x - previous.x, next.y - previous.y);
    previous = next;
  }
  return length;
}

/** The unit normal of a straight edge (left of travel), for parallel offsets. */
export function edgeNormal(from: LayoutPoint, to: LayoutPoint): LayoutPoint {
  const dx = to.x - from.x;
  const dy = to.y - from.y;
  const length = Math.hypot(dx, dy) || 1;
  return { x: -dy / length, y: dx / length };
}

function r(value: number): number {
  return Math.round(value * 10) / 10;
}

/** Traffic stroke width by count (A3.9): 1-2 thin, 3-9 medium, 10+ thick. */
export function trafficWidth(weight: number | undefined): number {
  const count = weight ?? 1;
  if (count >= 10) return 2;
  if (count >= 3) return 1.5;
  return 1;
}

/** Bundle stroke width by count (clusters): 1 px for one edge, about 2.5 px for a hundred. */
export function bundleWidth(count: number): number {
  return Math.min(3, 1 + Math.log10(Math.max(1, count)) * 0.75);
}
