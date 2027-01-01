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

/** Viewport heights mounted above and below the viewport. */
export const TURN_WINDOW_OVERSCAN = 1.5;
/** The window moves once the viewport comes this close (in viewport heights) to its edge. */
export const TURN_WINDOW_MARGIN = 0.5;
/** Measured turns this many either side of the window stay in the DOM,
 * parked (`hidden="until-found"` at their measured size), so the browser's
 * find-in-page still reaches them. */
export const TURN_FIND_BAND = 20;

export interface TurnMeasurement {
  /** Border-box block size in CSS pixels. */
  height: number;
  /** Render key the turn was measured under: its content and anything else
   * that changes how it renders (such as the day it follows). */
  key: string;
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
  keys: readonly string[];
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
  return measurement && measurement.key === input.keys[index] ? measurement : null;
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
  renderKey: (turn: T, index: number) => string,
  /** Turns holding something the reader must act on, such as a pending
   * approval: mounted wherever the reader is, so windowing never hides it. */
  actionable: ReadonlySet<string> = NO_ACTIONABLE_TURNS,
): TurnWindow {
  const measurements = React.useRef(new Map<string, TurnMeasurement>());
  const widthTimer = React.useRef<number | null>(null);
  const geometry = React.useRef({ width: 0, gap: 0, top: 0, viewportHeight: 0 });
  const turnsRef = React.useRef(turns);
  turnsRef.current = turns;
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
  indexes.current = indexById;
  React.useLayoutEffect(() => {
    // When the identity log trims, also release the keys (including rich
    // content) of the turns it no longer contains.
    if (!enabled) { measurements.current.clear(); return; }
    for (const id of measurements.current.keys()) {
      if (!indexById.has(id)) measurements.current.delete(id);
    }
  }, [enabled, indexById]);
  const keysRef = React.useRef(keys);
  keysRef.current = keys;
  // A prepend or a log trim shifts the indexes of all surviving turns.
  // Keep selection, focus and jumps attached to the same turn.
  const pins = React.useRef({ selection: new Set<string>(), focus: new Set<string>(), jump: new Set<string>() });
  const actionableRef = React.useRef(actionable);
  actionableRef.current = actionable;
  const [plan, setPlan] = React.useState<(TurnWindowPlan & { positions: Map<string, number> }) | null>(null);
  const planRef = React.useRef(plan);
  planRef.current = plan;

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
      const first = body.querySelector<HTMLElement>(":scope > [data-conversation-turn-id], :scope > [data-conversation-spacer]");
      if (first) geometry.current.top = first.offsetTop;
      replan();
    });
    observer.observe(body);
    const observeTurns = () => {
      // A parked turn has the size of its placeholder. Unobserve it so
      // unparking always delivers a fresh measurement, even when reflow at
      // another width produces the same height as the old placeholder.
      for (const element of [...indexOf.keys()]) {
        if (element.parentNode === body && !element.hasAttribute("hidden")) continue;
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
  const pendingFocus = React.useRef<string | null>(null);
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
    keys: string[];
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
        && keys.every((key, index) => index === tail || key === previous.keys[index])) {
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
    const mounted = new Set(remap(plan.mounted));
    for (let i = 0; i < turns.length; i += 1) {
      const measurement = measurements.current.get(turns[i].id);
      if (!measurement || measurement.key !== keys[i]) mounted.add(i);
    }
    const parked = remap(plan.parked).filter((index) => !mounted.has(index));
    return turnSlots(turns, [...mounted].sort((a, b) => a - b), measurements.current, geometry.current.gap, parked);
  }, [enabled, plan, turns, keys, indexById]);

  React.useLayoutEffect(() => {
    // The slot list owns both the direct children and their parked state.
    // Updating streamed text inside a slot does not alter observations.
    observeMounted.current?.();
  }, [slots]);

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
