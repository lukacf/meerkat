// Pan and zoom for the graph (design spec A3.9): wheel zoom around the
// pointer between 0.25x and 3x, drag to pan, fit with the canvas's 32 px
// inner padding. Pure functions; GraphView owns the state. This is the one
// zoom-pan module the console's graphs share.

import type { GraphLayout, LayoutBounds, LayoutPoint } from "../layout/types";
import type { VizViewport } from "./types";

export const ZOOM = {
  min: 0.25,
  max: 3,
  /** One wheel notch. */
  step: 1.12,
  /** One press of + or - or a zoom button. */
  buttonStep: 1.25,
  pad: 32,
} as const;

export const IDENTITY_VIEWPORT: VizViewport = { tx: 0, ty: 0, scale: 1 };

export function clampScale(scale: number, min: number = ZOOM.min, max: number = ZOOM.max): number {
  return Math.min(max, Math.max(min, scale));
}

/** Offsets in screen pixels. Leave the same gutter at either end as
 * the initial fit. Ignore rounding when a card grid fills the width. */
export function graphScrollAxis(start: number, length: number, extent: number, scale: number, pad: number) {
  const size = length * scale;
  if (extent <= 0 || size <= 0 || size + pad <= extent + 1) return null;
  const max = Math.ceil(size + 2 * pad - extent);
  return { origin: pad - start * scale, max, extent };
}

/** Allow some space beside a scrollable document, but keep the work
 * reachable when a trackpad coasts far past its first or last row. */
export function constrainDocument(
  viewport: VizViewport,
  bounds: LayoutBounds,
  width: number,
  height: number,
  pad: number = ZOOM.pad,
): VizViewport {
  const { scale } = viewport;
  const axis = (shift: number, start: number, length: number, extent: number) => {
    if (extent <= 0 || length <= 0) return shift;
    const range = graphScrollAxis(start, length, extent, scale, pad);
    if (range) return Math.max(range.origin - range.max, Math.min(shift, range.origin));
    const visible = Math.min(length * scale / 2, extent * 0.75);
    return Math.max(visible - (start + length) * scale, Math.min(shift, extent - visible - start * scale));
  };
  const tx = axis(viewport.tx, bounds.x, bounds.w, width);
  const ty = axis(viewport.ty, bounds.y, bounds.h, height);
  return tx === viewport.tx && ty === viewport.ty ? viewport : { tx, ty, scale };
}

/** A long link can leave whole stretches of the graph empty. Keep a
 * scroll on its chosen axis. For zoom, keep the point under the cursor
 * unless all the cards would disappear. */
export function followCardScroll(
  viewport: VizViewport,
  cards: readonly RevealBox[],
  width: number,
  height: number,
  axis: "x" | "y" | "zoom",
): VizViewport {
  if (width <= 0 || height <= 0) return viewport;
  let nearest: RevealBox | undefined;
  let distance = Infinity;
  for (const card of cards) {
    const dx = Math.abs(card.x * viewport.scale + viewport.tx - width / 2);
    const dy = Math.abs(card.y * viewport.scale + viewport.ty - height / 2);
    const across = dx < width / 2;
    const down = dy < height / 2;
    if (across && down) return viewport;
    if (axis === "zoom") {
      // A wide card can fill the window even with its centre outside.
      const halfW = card.w * viewport.scale / 2;
      const halfH = card.h * viewport.scale / 2;
      if (dx < width / 2 + halfW - Math.min(halfW, 64, width / 3)
        && dy < height / 2 + halfH - Math.min(halfH, 24, height / 3)) return viewport;
    } else if (axis === "x" ? !across : !down) continue;
    const score = dx / width + dy / height;
    if (score < distance) {
      nearest = card;
      distance = score;
    }
  }
  if (!nearest) return viewport;
  if (axis === "zoom") return revealViewport(viewport, nearest, width, height, Math.min(24, width / 4, height / 4));
  return axis === "x"
    ? { ...viewport, ty: height / 2 - nearest.y * viewport.scale }
    : { ...viewport, tx: width / 2 - nearest.x * viewport.scale };
}

/** Keep the card under the zoom gesture on the same line when an
 * independent grid gains or loses columns. If a whole axis fits, show
 * it all. The document clamp handles the first and last scroll stops. */
export function reflowCardViewport(
  viewport: VizViewport,
  previous: GraphLayout,
  next: GraphLayout,
  size: { width: number; height: number },
  pad: number,
  pivot: LayoutPoint | null,
): VizViewport {
  const { width, height } = size;
  const { scale, tx, ty } = viewport;
  const x = ((pivot?.x ?? width / 2) - tx) / scale;
  const y = ((pivot?.y ?? height / 2) - ty) / scale;
  let distance = Infinity;
  let top = ty;
  let left = tx;
  for (const box of previous.nodes.values()) {
    const dx = Math.max(0, Math.abs(box.x - x) - box.w / 2);
    const dy = Math.max(0, Math.abs(box.y - y) - box.h / 2);
    const score = dx * dx + dy * dy;
    if (score >= distance) continue;
    const target = next.nodes.get(box.id);
    if (!target) continue;
    distance = score;
    top = ty + (box.y - target.y) * scale;
    left = tx + (box.x - target.x) * scale;
    if (!score) break;
  }
  const bounds = next.bounds;
  if (!graphScrollAxis(bounds.x, bounds.w, width, scale, pad)) left = (width - bounds.w * scale) / 2 - bounds.x * scale;
  if (previous.bounds.y * scale + ty >= 0 || !graphScrollAxis(bounds.y, bounds.h, height, scale, pad)) {
    top = pad - bounds.y * scale;
  }
  return { tx: left, ty: top, scale };
}

/** Zoom by `factor` keeping the screen point (px, py) over the same world point. */
export function zoomAt(viewport: VizViewport, factor: number, px: number, py: number): VizViewport {
  const scale = clampScale(viewport.scale * factor);
  if (scale === viewport.scale) return viewport;
  const wx = (px - viewport.tx) / viewport.scale;
  const wy = (py - viewport.ty) / viewport.scale;
  return { scale, tx: px - wx * scale, ty: py - wy * scale };
}

/** One finger moved while the other held still. Scale around the old
 * midpoint and move that point to the new midpoint, also at zoom limits. */
export function pinchAt(
  viewport: VizViewport,
  pivotX: number,
  pivotY: number,
  fromX: number,
  fromY: number,
  dx: number,
  dy: number,
): VizViewport {
  const x = fromX - pivotX;
  const y = fromY - pivotY;
  const before = Math.hypot(x, y);
  const after = Math.hypot(x + dx, y + dy);
  // When the fingers meet, the direction and ratio are undefined.
  const scaled = Math.min(before, after) < 2 ? viewport
    : zoomAt(viewport, after / before, pivotX + x / 2, pivotY + y / 2);
  return { ...scaled, tx: scaled.tx + dx / 2, ty: scaled.ty + dy / 2 };
}

/** Zoom to an exact scale around the screen point (px, py). */
export function zoomTo(viewport: VizViewport, scale: number, px: number, py: number): VizViewport {
  return zoomAt(viewport, clampScale(scale) / viewport.scale, px, py);
}

export interface FitLimits {
  /** Never shrink below this (cards keep 10 px titles; marks keep their spacing). */
  minScale: number;
  /** Never enlarge beyond this. */
  maxScale: number;
  /** Pin a short picture to the top instead of centring it (layered reads like a document). */
  alignTop?: boolean;
}

/** Room to keep clear at each side of the frame, in px. */
export interface FitPadding {
  top: number;
  right: number;
  bottom: number;
  left: number;
}

/**
 * The view that shows `bounds` in a `width` x `height` frame: as large as
 * fits within the limits, centred in the padded frame on any axis that fits,
 * pinned to the top-left on an axis that does not (a big graph opens
 * readable, then pans). The padding keeps content clear of the chrome.
 */
export function fitViewport(
  bounds: LayoutBounds,
  width: number,
  height: number,
  limits: FitLimits,
  pad: number | FitPadding = ZOOM.pad,
): VizViewport {
  if (width <= 0 || height <= 0 || bounds.w <= 0 || bounds.h <= 0) return IDENTITY_VIEWPORT;
  const p = typeof pad === "number" ? { top: pad, right: pad, bottom: pad, left: pad } : pad;
  const innerW = Math.max(1, width - p.left - p.right);
  const innerH = Math.max(1, height - p.top - p.bottom);
  const contain = Math.min(innerW / bounds.w, innerH / bounds.h);
  const scale = Math.max(limits.minScale, Math.min(limits.maxScale, contain));
  const slackX = innerW - bounds.w * scale;
  const slackY = innerH - bounds.h * scale;
  const tx = p.left + (slackX >= 0 ? slackX / 2 : 0) - bounds.x * scale;
  const ty = p.top + (slackY >= 0 && !limits.alignTop ? slackY / 2 : 0) - bounds.y * scale;
  return { tx, ty, scale };
}

/** A box in layout coordinates, (x, y) its centre. */
export interface RevealBox {
  x: number;
  y: number;
  w: number;
  h: number;
}

/**
 * The smallest pan that brings `box` inside the frame with `margin` to
 * spare; a box too large for the frame shows its top-left corner. The same
 * viewport object comes back when the box is already in view.
 */
export function revealViewport(viewport: VizViewport, box: RevealBox, width: number, height: number, margin = 24): VizViewport {
  const axis = (t: number, start: number, size: number, extent: number): number => {
    const low = t + start * viewport.scale;
    const high = t + (start + size) * viewport.scale;
    if (high - low + 2 * margin > extent || low < margin) return t + (margin - low);
    if (high > extent - margin) return t - (high - (extent - margin));
    return t;
  };
  const tx = axis(viewport.tx, box.x - box.w / 2, box.w, width);
  const ty = axis(viewport.ty, box.y - box.h / 2, box.h, height);
  return tx === viewport.tx && ty === viewport.ty ? viewport : { ...viewport, tx, ty };
}

/** Centre the world point (wx, wy) in the frame at the current scale. */
export function centreOn(viewport: VizViewport, wx: number, wy: number, width: number, height: number): VizViewport {
  return { ...viewport, tx: width / 2 - wx * viewport.scale, ty: height / 2 - wy * viewport.scale };
}

/** The world rectangle the frame shows. */
export function visibleWorld(viewport: VizViewport, width: number, height: number): LayoutBounds {
  return { x: -viewport.tx / viewport.scale, y: -viewport.ty / viewport.scale, w: width / viewport.scale, h: height / viewport.scale };
}

/** Whether the content overflows the frame by 20 % at this zoom. */
export function contentOverflows(bounds: LayoutBounds, viewport: VizViewport, width: number, height: number): boolean {
  if (width <= 0 || height <= 0) return false;
  return bounds.w * viewport.scale > width * 1.2 || bounds.h * viewport.scale > height * 1.2;
}

/**
 * The minimap's cue (A3.9): the content overflows the frame by 20 %, or the
 * view is zoomed in past what shows it all (part of it lies out of view).
 */
export function needsMinimap(bounds: LayoutBounds, viewport: VizViewport, width: number, height: number, slack = 24): boolean {
  if (width <= 0 || height <= 0 || bounds.w <= 0 || bounds.h <= 0) return false;
  if (contentOverflows(bounds, viewport, width, height)) return true;
  const x0 = bounds.x * viewport.scale + viewport.tx;
  const y0 = bounds.y * viewport.scale + viewport.ty;
  const x1 = x0 + bounds.w * viewport.scale;
  const y1 = y0 + bounds.h * viewport.scale;
  return x0 < -slack || y0 < -slack || x1 > width + slack || y1 > height + slack;
}

export function viewportTransform(viewport: VizViewport): string {
  return `translate(${round(viewport.tx)} ${round(viewport.ty)}) scale(${round(viewport.scale, 4)})`;
}

function round(value: number, digits = 2): number {
  const k = 10 ** digits;
  return Math.round(value * k) / k;
}

/** Wheel deltas in pixels, whatever the event's delta mode. */
export function wheelPixels(event: Pick<WheelEvent, "deltaX" | "deltaY" | "deltaMode">): { dx: number; dy: number } {
  const unit = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? 400 : 1;
  return { dx: event.deltaX * unit, dy: event.deltaY * unit };
}

/** The zoom factor for a wheel event: one step per notch, smooth for trackpads. */
export function wheelZoomFactor(event: Pick<WheelEvent, "deltaY" | "deltaMode" | "ctrlKey">): number {
  const { dy } = wheelPixels({ deltaX: 0, deltaY: event.deltaY, deltaMode: event.deltaMode });
  if (dy === 0) return 1;
  // A notch is about 100 px; pinch gestures arrive as small ctrl-wheel deltas.
  const notches = Math.max(-4, Math.min(4, -dy / (event.ctrlKey ? 25 : 100)));
  return ZOOM.step ** notches;
}
