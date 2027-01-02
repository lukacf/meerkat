import * as React from "react";

import { selectionChangeIsInTextField } from "../../../packages/console-components/src/conversation/selection-change";

/// Transcript windowing by measured turn heights (#544).
///
/// Only the turns near the viewport are mounted. A run of other turns is
/// replaced by one spacer whose height is the sum of those turns' measured
/// border-box heights plus the flex gaps between them, so the scroll height
/// and everything under the viewport stay exactly where they were. Never
/// replace unmeasured or changed content with a guess. While resizing, keep
/// the last measured offscreen placeholders until they can be refreshed
/// at the new width without mounting the entire history during a drag.

const RESIZE_QUIET_MS = 100;
const WIDTH_BATCH = 24;
export const MAX_FIRST_PAINT_TURNS = 4;
export const RETURN_TURNS = 8;

/** Viewport heights mounted above and below the viewport. */
export const TURN_WINDOW_OVERSCAN = 1.5;
/** The window moves once the viewport comes this close (in viewport heights) to its edge. */
export const TURN_WINDOW_MARGIN = 0.5;
/** Measured turns this many either side of the window stay in the DOM,
 * parked (`hidden="until-found"` at their measured size), so the browser's
 * find-in-page still reaches them. */
export const TURN_FIND_BAND = 20;

type TurnRenderKey = string | readonly string[];

// A rebuilt turn can have identical rows. Compare all parts exactly,
// starting at the end where streaming usually changes the last row.
function sameTurnKey(left: TurnRenderKey, right: TurnRenderKey): boolean {
  if (left === right) return true;
  if (!Array.isArray(left) || !Array.isArray(right) || left.length !== right.length) return false;
  for (let i = left.length - 1; i >= 0; i--) if (left[i] !== right[i]) return false;
  return true;
}

export interface TurnMeasurement {
  /** Border-box block size in CSS pixels. */
  height: number;
  /** Render key the turn was measured under: its content and anything else
   * that changes how it renders (such as the day it follows). */
  key: TurnRenderKey;
  /** Content width the turn was measured at. */
  width: number;
}

// A range planned with missing heights can span an entire newly opened
// page. Once measured, compute the actual overscan before reusing a range.
type TurnRange = { from: number; to: number; provisional?: true };

export interface TurnWindowInput {
  /** Turns in transcript order (the revealed range). */
  turns: readonly { id: string }[];
  measurements: ReadonlyMap<string, TurnMeasurement>;
  /** Each turn's render key now. */
  keys: readonly TurnRenderKey[];
  /** Content width of the transcript now. */
  width: number;
  /** Flex gap between turns. */
  gap: number;
  /** Offset of the first turn's top within the scroll content. */
  top: number;
  scrollTop: number;
  viewportHeight: number;
  /** Indexes currently mounted around the viewport, for hysteresis. */
  current: TurnRange | null;
  /** Indexes that must stay mounted: a selection, keyboard focus, a requested jump. */
  pinned: ReadonlySet<number>;
  /** Extra offscreen turns to refresh after a resize. Zero holds their
   * last measured heights during a drag. Omit for a full measurement. */
  widthBatch?: number;
}

export interface TurnWindowPlan {
  /** The window around the viewport, half-open. */
  range: TurnRange;
  /** Every mounted index, ascending. */
  mounted: number[];
  /** Measured indexes kept in the DOM but parked, ascending. */
  parked: number[];
}

function measured(input: TurnWindowInput, index: number): TurnMeasurement | null {
  const turn = input.turns[index];
  const measurement = input.measurements.get(turn.id);
  return measurement && sameTurnKey(measurement.key, input.keys[index]) ? measurement : null;
}

/// Which turns to mount. Pure: the hook supplies geometry it read after layout.
export function planTurnWindow(input: TurnWindowInput): TurnWindowPlan {
  const count = input.turns.length;
  if (count === 0) return { range: { from: 0, to: 0 }, mounted: [], parked: [] };
  // Turn tops from measured heights. A turn without a valid measurement is
  // mounted regardless, so its slot is only used for placing the viewport.
  const tops = new Array<number>(count + 1);
  tops[0] = input.top;
  const unmeasured: number[] = [];
  const refresh: number[] = [];
  for (let i = 0; i < count; i += 1) {
    const measurement = measured(input, i);
    if (!measurement) unmeasured.push(i);
    else if (measurement.width !== input.width && refresh.length < (input.widthBatch ?? count)) refresh.push(i);
    tops[i + 1] = tops[i] + (measurement?.height ?? 0) + input.gap;
  }
  const viewTop = input.scrollTop;
  const viewBottom = input.scrollTop + input.viewportHeight;
  const firstEndingAfter = (y: number) => {
    let lo = 0;
    let hi = count;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (tops[mid + 1] - input.gap > y) hi = mid;
      else lo = mid + 1;
    }
    return lo;
  };
  const firstStartingAfter = (y: number) => {
    let lo = 0;
    let hi = count;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (tops[mid] > y) hi = mid;
      else lo = mid + 1;
    }
    return lo;
  };
  const span = (above: number, below: number) => ({
    from: Math.min(count - 1, firstEndingAfter(viewTop - above * input.viewportHeight)),
    to: Math.max(1, firstStartingAfter(viewBottom + below * input.viewportHeight)),
  });
  // Keep the current window while it still covers the viewport with margin.
  const needed = span(TURN_WINDOW_MARGIN, TURN_WINDOW_MARGIN);
  const current = input.current;
  const range: TurnRange = !unmeasured.length && current && !current.provisional
      && current.from <= needed.from && current.to >= needed.to && current.to <= count
    ? current
    : span(TURN_WINDOW_OVERSCAN, TURN_WINDOW_OVERSCAN);
  if (unmeasured.length) range.provisional = true;
  // With the row tops known, only walk the window, the find band and the
  // explicit exceptions. A typical reply has one unmeasured turn at most.
  const mounted = new Set(unmeasured);
  for (const index of refresh) mounted.add(index);
  for (const index of input.pinned) if (index >= 0 && index < count) mounted.add(index);
  mounted.add(count - 1);
  const parked: number[] = [];
  const first = Math.max(0, range.from - TURN_FIND_BAND);
  const last = Math.min(count, range.to + TURN_FIND_BAND);
  for (let i = first; i < last; i += 1) {
    if (i >= range.from && i < range.to) mounted.add(i);
    else if (!mounted.has(i)) parked.push(i);
  }
  return { range, mounted: [...mounted].sort((a, b) => a - b), parked };
}

/** A transcript slot: a mounted turn, or a spacer standing for a run of turns. */
export type TurnSlot =
  | { kind: "turn"; index: number }
  | { kind: "parked"; index: number; height: number }
  | { kind: "spacer"; from: number; to: number; height: number };

/// Slots in order. A spacer for turns [from, to) is their heights plus the
/// gaps between them; the flex gap around it is the gap around any turn.
export function turnSlots(
  turns: readonly { id: string }[],
  mounted: readonly number[],
  measurements: ReadonlyMap<string, TurnMeasurement>,
  gap: number,
  parked: readonly number[] = [],
): TurnSlot[] {
  const slots: TurnSlot[] = [];
  let next = 0;
  const spacer = (from: number, to: number) => {
    if (from >= to) return;
    let height = gap * (to - from - 1);
    for (let i = from; i < to; i += 1) height += measurements.get(turns[i].id)?.height ?? 0;
    slots.push({ kind: "spacer", from, to, height });
  };
  const isMounted = new Set(mounted);
  for (const index of [...new Set([...mounted, ...parked])].sort((a, b) => a - b)) {
    spacer(next, index);
    slots.push(isMounted.has(index)
      ? { kind: "turn", index }
      : { kind: "parked", index, height: measurements.get(turns[index].id)?.height ?? 0 });
    next = index + 1;
  }
  spacer(next, turns.length);
  return slots;
}

interface SavedPage {
  source: object;
  count: number;
  scope: string;
  returning?: boolean;
}

// The immutable page owns its measurements. Bound the last two generations
// even when the host retains many histories. No DOM or reader state is saved.
type ReturnHint = { scope: string; scale: number; ready: boolean };
type SavedHeights = { singleHeight?: number; edge?: number; hint: ReturnHint; layout: string; rows: TurnMeasurement[] };
type PageCache = {
  recent: WeakMap<object, SavedHeights>;
  older: WeakMap<object, SavedHeights>;
  admissions: number;
};
const byShell = new WeakMap<Element, PageCache>();
// A remount can render before it has a shell ref. Keep only a scheduling
// hint for recently measured pages. It cannot supply rows or heights.
// The resize observer below still checks the shell, scope and layout.
let recent = new WeakMap<object, ReturnHint>();
let older = new WeakMap<object, ReturnHint>();
let admissions = 0;

export function recentlyMeasured(source: object, scope: string) {
  const hint = recent.get(source) ?? older.get(source);
  return typeof window !== "undefined" && hint?.scope === scope && hint.ready && hint.scale === window.devicePixelRatio;
}

function remember(shell: Element, page: SavedPage, layout: string, rows: TurnMeasurement[], singleHeight?: number) {
  let chars = 0;
  for (const { key } of rows) {
    if (typeof key === "string") chars += key.length;
    else for (const part of key) chars += part.length;
  }
  if (chars > 512 * 1024) return;
  const cache = byShell.get(shell);
  const next = !cache || cache.admissions === 2
    ? { recent: new WeakMap<object, SavedHeights>(), older: cache?.recent ?? new WeakMap(), admissions: 0 }
    : cache;
  // Scaled openings need the settled inset before taking a selection.
  const scale = window.devicePixelRatio;
  const hint = { scope: page.scope, scale, ready: scale === 1 };
  next.recent.set(page.source, { hint, layout, singleHeight, rows: rows.map(row => ({ ...row })) });
  next.admissions++;
  byShell.set(shell, next);
  if (admissions === 2) {
    older = recent;
    recent = new WeakMap();
    admissions = 0;
  }
  recent.set(page.source, hint);
  admissions++;
}

// Scroll offsets snap to device pixels but the content height is fractional.
// Record only the final turn's inset at the end, never a reading position.
function endInset(body: HTMLElement) {
  if (!body.clientHeight || Math.abs(body.scrollHeight - body.clientHeight - body.scrollTop) > 1) return;
  const rows = body.querySelectorAll<HTMLElement>(":scope > [data-conversation-turn-id]");
  const last = rows[rows.length - 1];
  if (last && !last.hidden) return body.getBoundingClientRect().bottom - last.getBoundingClientRect().bottom;
}

function pageLayout(shell: Element, style: CSSStyleDeclaration, width: number) {
  const doc = shell.ownerDocument;
  if (doc.fonts?.status === "loading") return;
  return JSON.stringify([width, window.innerWidth, window.innerHeight, window.devicePixelRatio,
    shell.getAttribute("data-cc-theme"), shell.getAttribute("data-cc-density"), shell.getAttribute("data-cc-variant"),
    style.font, style.lineHeight, style.rowGap, style.direction, new Date().toDateString(),
    doc.fonts && Array.from(doc.fonts, face => [face.family, face.weight, face.status])]);
}

const NO_ACTIONABLE_TURNS: ReadonlySet<string> = new Set();

export interface TurnWindow {
  slots: TurnSlot[];
  /** Mount a turn now (a jump or restore); false when it is not in the revealed range. */
  mount: (index: number) => boolean;
  /** Mount the turn with this id (once it is revealed) and move keyboard focus to it. */
  focusTurn: (id: string) => void;
}

/// Window the turns rendered into `bodyRef`, a flex column whose direct
/// children include `[data-conversation-turn-id]` turn elements. Disabled,
/// every turn is mounted (the unwindowed oracle).
export function useTurnWindow<T extends { id: string }>(
  bodyRef: React.RefObject<HTMLElement | null>,
  turns: readonly T[],
  enabled: boolean,
  /** A turn's render key: equal keys render equal heights at one width. */
  renderKey: (turn: T, index: number) => TurnRenderKey,
  /** Turns holding something the reader must act on, such as a pending
   * approval: mounted wherever the reader is, so windowing never hides it. */
  actionable: ReadonlySet<string> = NO_ACTIONABLE_TURNS,
  page?: SavedPage,
): TurnWindow {
  const measurements = React.useRef(new Map<string, TurnMeasurement>());
  const widthTimer = React.useRef<number | null>(null);
  const geometry = React.useRef({ width: 0, gap: 0, top: 0, viewportHeight: 0 });
  const turnsRef = React.useRef(turns);
  // Keys rather than turn objects: a full transcript derivation after the
  // log trims rebuilds every turn object with unchanged content, which must
  // not remount every turn to measure it again.
  const keys = React.useMemo(() => enabled ? turns.map(renderKey) : [], [enabled, turns, renderKey]);
  // One lookup shared by the commit and the resize observer. Most tokens
  // only change the last turn's contents, leaving every index the same.
  const indexes = React.useRef(new Map<string, number>());
  const indexById = React.useMemo(() => {
    const current = indexes.current;
    if (!enabled) return current;
    if (current.size === turns.length && turns.every((turn, index) => current.get(turn.id) === index)) return current;
    const next = new Map<string, number>();
    turns.forEach((turn, index) => next.set(turn.id, index));
    return next;
  }, [enabled, turns]);
  React.useLayoutEffect(() => {
    // When the identity log trims, also release the keys (including rich
    // content) of the turns it no longer contains.
    if (!enabled) { measurements.current.clear(); return; }
    for (const id of measurements.current.keys()) {
      if (!indexById.has(id)) measurements.current.delete(id);
    }
  }, [enabled, indexById]);
  const pageRef = React.useRef(page);
  // A long final reply may open alone, with a leading day separator
  // absent from the same turn in the full page. Compare like layouts.
  const single = React.useRef<{ page: SavedPage; shell: Element; layout: string; height: number } | null>(null);
  const returning = React.useRef<{
    page: SavedPage; rows: TurnMeasurement[]; shell: Element; layout: string;
    inlineSize: number; width: number; token: object;
  } | null>(null);
  const [revision, invalidate] = React.useReducer((value: number) => value + 1, 0);
  // Only the expansion of a freshly measured opening suffix can borrow the
  // old prefix. Keep measuring the tail. At scaled resolutions the find
  // band can park directly at its verified sizes instead of changing the
  // scroll range for one frame when parked placeholders replace real rows.
  const restored = React.useMemo(() => {
    const hint = returning.current;
    if (!enabled || !page || page !== hint?.page || page.count !== turns.length
        || keys.some((key, i) => !sameTurnKey(key, hint.rows[i].key))) return;
    const next = new Map(measurements.current);
    const suffix = page.returning ? RETURN_TURNS : MAX_FIRST_PAINT_TURNS;
    const park = page.returning && window.devicePixelRatio > 1 ? TURN_FIND_BAND : 0;
    for (let i = 0; i < turns.length - TURN_FIND_BAND - suffix + park; i++) {
      next.set(turns[i].id, { ...hint.rows[i] });
    }
    return { known: next, token: hint.token, park };
  }, [page, enabled, turns, keys, revision]);
  React.useLayoutEffect(() => {
    pageRef.current = page;
    if (single.current?.page.source !== page?.source || single.current?.page.scope !== page?.scope) single.current = null;
    // The shell can change between the observer delivery and expansion.
    // Reject stale heights before paint, even without a second delivery.
    if (restored && measurements.current !== restored.known) {
      const hint = returning.current;
      const body = bodyRef.current;
      const style = body && getComputedStyle(body);
      if (hint?.token === restored.token && body?.clientHeight && style
          && body.closest(".meta-shell") === hint.shell
          && body.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight) === hint.width
          && pageLayout(hint.shell, style, hint.inlineSize) === hint.layout) {
        measurements.current = restored.known;
      } else {
        invalidate();
      }
    }
    if (page !== returning.current?.page || restored) returning.current = null;
  }, [page, restored, bodyRef]);
  React.useLayoutEffect(() => {
    const body = bodyRef.current;
    if (body && page?.returning && turns.length === RETURN_TURNS) {
      // The browser may clamp a rounded scrollHeight - clientHeight to
      // a smaller, fractional range. Reserve the missing device pixels
      // above the opening before the controller positions the suffix.
      const scale = window.devicePixelRatio;
      const header = scale > 1 ? body.querySelector<HTMLElement>(":scope > .conv__updates:first-child") : null;
      const margin = header?.style.marginBlockStart;
      if (header && body.clientHeight) {
        const last = body.querySelectorAll<HTMLElement>(":scope > [data-conversation-turn-id]")[RETURN_TURNS - 1];
        if (last) {
          const end = body.scrollHeight - body.clientHeight;
          const actual = body.scrollTop + last.getBoundingClientRect().bottom
            + parseFloat(getComputedStyle(body).paddingBottom) - body.getBoundingClientRect().bottom;
          const shortfall = end - actual;
          const pixels = Math.round(shortfall * scale);
          if (pixels > 0 && shortfall < 1) {
            header.style.marginBlockStart = `${pixels / scale}px`;
          }
        }
      }
      return () => {
        body.style.removeProperty("--conv-return-translate");
        if (header) header.style.marginBlockStart = margin ?? "";
      };
    }
  }, [page, turns.length, bodyRef]);
  const keysRef = React.useRef(keys);
  // A prepend or a log trim shifts the indexes of all surviving turns.
  // Keep selection, focus and jumps attached to the same turn.
  const pins = React.useRef({ selection: new Set<string>(), focus: new Set<string>(), jump: new Set<string>() });
  const pendingFocus = React.useRef<string | null>(null);
  const actionableRef = React.useRef(actionable);
  const [plan, setPlan] = React.useState<(TurnWindowPlan & { positions: Map<string, number> }) | null>(null);
  const planRef = React.useRef(plan);
  // Observer callbacks must match the committed DOM while a transition yields.
  React.useLayoutEffect(() => {
    turnsRef.current = turns;
    indexes.current = indexById;
    keysRef.current = keys;
    actionableRef.current = actionable;
    planRef.current = plan;
  }, [turns, indexById, keys, actionable, plan]);

  const replan = React.useCallback(() => {
    const body = bodyRef.current;
    if (!enabled || !body) return;
    const current = turnsRef.current;
    const positions = indexes.current;
    const pinned = new Set<number>();
    for (const ids of [pins.current.selection, pins.current.focus, pins.current.jump, actionableRef.current]) {
      for (const id of ids) {
        const index = positions.get(id);
        if (index !== undefined) pinned.add(index);
      }
    }
    const previous = planRef.current;
    const next = planTurnWindow({
      turns: current,
      measurements: measurements.current,
      keys: keysRef.current,
      ...geometry.current,
      scrollTop: body.scrollTop,
      current: previous?.positions === positions ? previous.range : null,
      widthBatch: widthTimer.current === null ? WIDTH_BATCH : 0,
      pinned,
    });
    if (previous?.positions === positions && previous.mounted.length === next.mounted.length
      && previous.mounted.every((index, i) => index === next.mounted[i])
      && previous.parked.length === next.parked.length
      && previous.parked.every((index, i) => index === next.parked[i])
      && previous.range.provisional === next.range.provisional
      && previous.range.from === next.range.from && previous.range.to === next.range.to) return;
    const indexed = { ...next, positions };
    planRef.current = indexed;
    // Test-only accounting on the render-count sink (console render-counts).
    const sink = (globalThis as { __consoleRenderCounts?: Record<string, number> }).__consoleRenderCounts;
    if (sink) sink.TurnWindowPlans = (sink.TurnWindowPlans ?? 0) + 1;
    setPlan(indexed);
  }, [bodyRef, enabled]);

  const observeMounted = React.useRef<(() => void) | null>(null);
  // Measure after layout: a ResizeObserver callback reads geometry the frame
  // already computed. Turns are observed as they mount.
  React.useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!enabled || !body || typeof ResizeObserver === "undefined") return;
    const indexOf = new Map<Element, string>();
    const observer = new ResizeObserver((entries) => {
      // Compact splits keep the inactive pane mounted. Its zero-sized
      // boxes are not measurements and must not replace the saved window.
      if (!body.clientHeight || !body.clientWidth) return;
      const style = getComputedStyle(body);
      const width = body.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
      const gap = parseFloat(style.rowGap) || 0;
      if (geometry.current.width && width !== geometry.current.width) {
        // The next observer delivery measures each newly mounted batch
        // and replans the next one. Repeated width changes defer this
        // background work, never the active band or explicit jumps.
        if (widthTimer.current !== null) window.clearTimeout(widthTimer.current);
        widthTimer.current = window.setTimeout(() => {
          widthTimer.current = null;
          replan();
        }, RESIZE_QUIET_MS);
      }
      geometry.current = { ...geometry.current, width, gap, viewportHeight: body.clientHeight };
      const indexById = indexes.current;
      for (const entry of entries) {
        const id = indexOf.get(entry.target);
        if (id === undefined) continue;
        const index = indexById.get(id);
        // A parked turn reports its placeholder size, not a measurement.
        if (index === undefined || !entry.target.isConnected || entry.target.hasAttribute("hidden")) continue;
        const height = entry.borderBoxSize?.[0]?.blockSize ?? (entry.target as HTMLElement).offsetHeight;
        measurements.current.set(id, { height, key: keysRef.current[index], width });
      }
      const page = pageRef.current;
      const suffix = page?.returning ? RETURN_TURNS : MAX_FIRST_PAINT_TURNS;
      // Capture on the original full measurement pass. A partial batch
      // during resize or after revealing a spacer cannot refresh the page.
      if (page && indexById.size && (indexById.size <= suffix
          || entries.length >= page.count - suffix)) {
        const shell = body.closest(".meta-shell");
        const turn = entries.find(entry => indexOf.has(entry.target));
        const inlineSize = turn?.borderBoxSize?.[0]?.inlineSize ?? width;
        if (shell && turn && indexById.size === page.count) {
          const layout = pageLayout(shell, style, inlineSize);
          const rows = turnsRef.current.map(t => measurements.current.get(t.id));
          if (layout && rows.every((m): m is TurnMeasurement => !!m && m.height > 0 && m.width === width)) {
            const opening = single.current;
            const height = opening?.page.source === page.source && opening.page.scope === page.scope
              && opening.page.count === page.count && opening.shell === shell && opening.layout === layout
              ? opening.height : undefined;
            remember(shell, page, layout, rows, height);
          }
        } else if (indexById.size <= suffix) {
          const cache = shell && byShell.get(shell);
          const saved = cache?.recent.get(page.source) ?? cache?.older.get(page.source);
          const last = measurements.current.get(turnsRef.current.at(-1)!.id);
          const layout = shell && (saved || indexById.size === 1) ? pageLayout(shell, style, inlineSize) : undefined;
          if (indexById.size === 1 && shell && layout && last && last.height > 0) {
            single.current = { page, shell, layout, height: last.height };
          }
          const expected = indexById.size === 1 ? saved?.singleHeight : saved?.rows.at(-1)?.height;
          returning.current = shell && turn && saved && saved.hint.scope === page.scope && saved.rows.length === page.count
              && expected !== undefined && expected === last?.height && saved.rows.at(-1)?.width === width
              && saved.layout === layout
            ? { page, rows: saved.rows, shell, layout: saved.layout, inlineSize, width, token: {} } : null;
          // A selection during the opening captures a row's viewport
          // position. Match the settled page before that capture so the
          // prepend doesn't round its anchor to a different device pixel.
          if (page.returning && indexById.size === RETURN_TURNS && returning.current && saved?.edge !== undefined
              && !body.style.getPropertyValue("--conv-return-translate")) {
            const edge = endInset(body);
            if (edge !== undefined && edge !== saved.edge && Math.abs(edge - saved.edge) < 1) {
              body.style.setProperty("--conv-return-translate", `0 ${edge - saved.edge}px`);
            }
          }
        }
      }
      const first = body.querySelector<HTMLElement>(":scope > [data-conversation-turn-id], :scope > [data-conversation-spacer]");
      if (first) geometry.current.top = first.offsetTop;
      replan();
    });
    observer.observe(body);
    const observeTurns = () => {
      // A parked turn has the size of its placeholder. Unobserve it so
      // unparking always delivers a fresh measurement, even when reflow at
      // another width produces the same height as the old placeholder.
      for (const [element, previousId] of indexOf) {
        const id = element.parentNode === body ? element.getAttribute("data-conversation-turn-id") : null;
        if (id === previousId && !element.hasAttribute("hidden")) continue;
        // Attaching a prompt preserves the live answer's element but
        // changes its ID. Move the pins and restart observation below
        // so the new ID gets a measurement even at the same height.
        if (id && id !== previousId) {
          for (const ids of Object.values(pins.current)) {
            if (ids.delete(previousId)) ids.add(id);
          }
          if (pendingFocus.current === previousId) pendingFocus.current = id;
        }
        observer.unobserve(element);
        indexOf.delete(element);
      }
      for (const element of body.children) {
        if (indexOf.has(element) || element.hasAttribute("hidden")) continue;
        const id = element.getAttribute("data-conversation-turn-id");
        if (!id) continue;
        indexOf.set(element, id);
        observer.observe(element);
      }
    };
    observeMounted.current = observeTurns;
    let frame = 0;
    const onScroll = () => {
      if (frame) return;
      frame = window.requestAnimationFrame(() => { frame = 0; replan(); });
    };
    body.addEventListener("scroll", onScroll, { passive: true });
    // Never unmount what the reader is selecting or focused in.
    const turnIndex = (node: Node | null) => {
      const element = node instanceof Element ? node : node?.parentElement;
      const turn = element?.closest<HTMLElement>("[data-conversation-turn-id]");
      if (!turn || !body.contains(turn)) return -1;
      return indexes.current.get(turn.dataset.conversationTurnId ?? "") ?? -1;
    };
    const onSelection = (event?: Event) => {
      // A caret moving in a text field (every key typed into the composer)
      // selects nothing in the transcript, so with no selection pinned there
      // is nothing to compare and the selection is not read: reading it makes
      // the browser lay out at once when a streamed token has just changed
      // the page. A pinned selection is still compared: a click into a field
      // takes the selection out of the transcript, and the field's own event
      // is the only one a browser fires for that.
      if (pins.current.selection.size === 0 && selectionChangeIsInTextField(event)) return;
      const selection = body.ownerDocument.getSelection();
      const next = new Set<string>();
      if (selection && !selection.isCollapsed) {
        const a = turnIndex(selection.anchorNode);
        const b = turnIndex(selection.focusNode);
        if (a >= 0 || b >= 0) {
          const from = Math.min(a >= 0 ? a : b, b >= 0 ? b : a);
          const to = Math.max(a, b);
          for (let i = from; i <= to; i += 1) next.add(turnsRef.current[i].id);
        }
      }
      const same = next.size === pins.current.selection.size && [...next].every((i) => pins.current.selection.has(i));
      if (same) return;
      pins.current.selection = next;
      replan();
    };
    const onFocus = () => {
      const index = turnIndex(body.ownerDocument.activeElement);
      pins.current.focus = index >= 0 ? new Set([turnsRef.current[index].id]) : new Set();
      replan();
    };
    // Find-in-page reveals a parked turn: keep it mounted where the match is.
    const onBeforeMatch = (event: Event) => {
      const index = turnIndex(event.target as Node);
      if (index < 0) return;
      pins.current.jump = new Set([turnsRef.current[index].id]);
      replan();
    };
    // One release listener per gesture for the life of the pane. Repeated
    // search results and rail jumps can pin a new target before any input
    // reaches the transcript.
    const releaseJump = () => pins.current.jump.clear();
    body.addEventListener("wheel", releaseJump, { passive: true });
    body.addEventListener("pointerdown", releaseJump);
    body.addEventListener("keydown", releaseJump);
    body.addEventListener("beforematch", onBeforeMatch, true);
    body.ownerDocument.addEventListener("selectionchange", onSelection);
    body.addEventListener("focusin", onFocus);
    body.addEventListener("focusout", onFocus);
    return () => {
      observer.disconnect();
      observeMounted.current = null;
      if (widthTimer.current !== null) window.clearTimeout(widthTimer.current);
      widthTimer.current = null;
      if (frame) window.cancelAnimationFrame(frame);
      body.removeEventListener("scroll", onScroll);
      body.removeEventListener("wheel", releaseJump);
      body.removeEventListener("pointerdown", releaseJump);
      body.removeEventListener("keydown", releaseJump);
      body.removeEventListener("beforematch", onBeforeMatch, true);
      body.ownerDocument.removeEventListener("selectionchange", onSelection);
      body.removeEventListener("focusin", onFocus);
      body.removeEventListener("focusout", onFocus);
    };
  }, [bodyRef, enabled, replan]);

  // A mounted turn's size is tracked by the observer, so its measurement
  // holds for whatever key it renders under now. A turn whose key changes
  // while unmounted is measured again by mounting it.
  React.useLayoutEffect(() => {
    if (!enabled) return;
    const body = bodyRef.current;
    if (body) {
      for (const element of body.children) {
        const id = element.getAttribute("data-conversation-turn-id");
        if (!id) continue;
        const index = indexById.get(id);
        const measurement = index === undefined ? undefined : measurements.current.get(turns[index].id);
        if (index !== undefined && measurement && !element.hasAttribute("hidden")) measurement.key = keys[index];
      }
    }
    // No replan here: reading scrollTop mid-commit forces layout. Changed
    // turns mount (see slots) and the observer replans after layout.
  }, [turns, keys, enabled, bodyRef, indexById]);

  // A card that appears inside an unmounted turn changes no mounted element,
  // so nothing else would replan to mount it.
  const actionableKey = [...actionable].sort().join("\n");
  const actionableKeyRef = React.useRef(actionableKey);
  React.useEffect(() => {
    if (actionableKeyRef.current === actionableKey) return;
    actionableKeyRef.current = actionableKey;
    replan();
  }, [actionableKey, replan]);

  const mount = React.useCallback((index: number) => {
    if (index < 0 || index >= turnsRef.current.length) return false;
    // Pinned until the reader scrolls: the window then forms around it.
    pins.current.jump = new Set([turnsRef.current[index].id]);
    replan();
    return true;
  }, [replan]);

  // Keyboard focus moving to a turn that is not mounted yet lands once it is.
  const focusTurn = React.useCallback((id: string) => {
    pendingFocus.current = id;
    const index = enabled ? indexes.current.get(id) ?? -1 : turnsRef.current.findIndex((turn) => turn.id === id);
    if (index >= 0) {
      pins.current.focus = new Set([id]);
      mount(index);
    }
    // Already mounted: focus now; otherwise the layout effect below does.
    const element = bodyRef.current?.querySelector<HTMLElement>(`:scope > [data-conversation-turn-id="${CSS.escape(id)}"]:not([hidden])`);
    if (element) { pendingFocus.current = null; element.focus(); }
  }, [bodyRef, enabled, mount]);

  const committed = React.useRef<{
    plan: TurnWindowPlan;
    positions: Map<string, number>;
    keys: TurnRenderKey[];
    width: number;
    gap: number;
    slots: TurnSlot[];
  } | null>(null);
  const slots = React.useMemo(() => {
    if (!enabled || !plan) return turns.map((_, index): TurnSlot => ({ kind: "turn", index }));
    const previous = committed.current;
    // The newest turn is always mounted. If only its content changed,
    // none of the parked turns or spacer heights need to be rebuilt.
    const tail = turns.length - 1;
    if (previous && previous.plan === plan && previous.positions === indexById
        && previous.width === geometry.current.width && previous.gap === geometry.current.gap
        && plan.mounted.at(-1) === tail
        && keys.every((key, index) => index === tail || sameTurnKey(key, previous.keys[index]))) {
      return previous.slots;
    }
    // Before the next measurement pass, carry the mounted window across
    // the edit by ID. Reusing the old indexes would park the visible rows
    // for a frame, or remove them along with their focus and selection.
    const oldIds = plan.positions === indexById ? null : Array.from(plan.positions.keys());
    const remap = (indexes: number[]) => oldIds ? indexes.flatMap(index => {
      const current = indexById.get(oldIds[index]);
      return current === undefined ? [] : [current];
    }) : indexes;
    const known = restored?.known ?? measurements.current;
    const mounted = new Set(remap(plan.mounted));
    for (let i = 0; i < turns.length; i += 1) {
      const measurement = known.get(turns[i].id);
      if (!measurement || !sameTurnKey(measurement.key, keys[i])) mounted.add(i);
    }
    const parked = remap(plan.parked).filter((index) => !mounted.has(index));
    if (restored?.park && oldIds?.length === RETURN_TURNS) {
      const first = turns.length - RETURN_TURNS;
      for (let i = first - restored.park; i < first; i++) parked.push(i);
    }
    return turnSlots(turns, [...mounted].sort((a, b) => a - b), known, geometry.current.gap, parked);
  }, [enabled, plan, turns, keys, indexById, restored]);

  React.useLayoutEffect(() => {
    // The slot list owns both the direct children and their parked state.
    // Updating streamed text inside a slot does not alter observations.
    observeMounted.current?.();
  }, [slots]);

  // The spacer can round differently from a column of all turns. Capture
  // only after the first virtualized layout has reached the end.
  React.useEffect(() => {
    if (!page || turns.length !== page.count || slots[0]?.kind !== "spacer") return;
    const body = bodyRef.current;
    const shell = body?.closest(".meta-shell");
    const cache = shell && byShell.get(shell);
    const saved = cache?.recent.get(page.source) ?? cache?.older.get(page.source);
    if (body && saved && saved.hint.scope === page.scope && saved.edge === undefined) {
      const edge = endInset(body);
      if (edge !== undefined && saved.hint.scale === window.devicePixelRatio) {
        saved.edge = edge;
        saved.hint.ready = true;
      }
    }
  }, [page, turns.length, slots, bodyRef]);

  React.useLayoutEffect(() => {
    // A changed, previously unmounted turn can be temporarily mounted to
    // measure it. Only reuse slots after the observer has settled the plan.
    committed.current = enabled && plan && slots.filter((slot) => slot.kind === "turn").length === plan.mounted.length
      ? { plan, positions: indexById, keys, width: geometry.current.width, gap: geometry.current.gap, slots }
      : null;
  }, [enabled, plan, slots, indexById, keys]);

  React.useLayoutEffect(() => {
    const id = pendingFocus.current;
    if (!id) return;
    const element = bodyRef.current?.querySelector<HTMLElement>(`:scope > [data-conversation-turn-id="${CSS.escape(id)}"]:not([hidden])`);
    if (!element) return;
    pendingFocus.current = null;
    element.focus();
  });

  return React.useMemo(() => ({ slots, mount, focusTurn }), [slots, mount, focusTurn]);
}
