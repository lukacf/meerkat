// Keep viewport changes local to a measured list. Scrolling should not
// rebuild the surrounding chart, header, filters or detail pane.
import React from "react";

/** A small first paint before ResizeObserver has measured the viewport. */
const INITIAL_ROWS = 48;

interface VirtualRowsInput<T extends { key: string }> {
  items: readonly T[];
  estimate: (item: T) => number;
  density: string;
  scrollRef: React.RefObject<HTMLElement | null>;
  /** The list inside the scroller when content sits above it. */
  listRef?: React.RefObject<HTMLElement | null>;
  overscanPx?: number;
  /** A newest-first feed can insert many rows above the reader in one
   * frame. Keep the same rows visible, except at the live edge. Requires
   * overflow-anchor: none on the scroll container. */
  preserveAnchor?: boolean;
  initialRows?: number;
  apiRef?: React.Ref<VirtualRowsApi>;
  children: (window: RowWindow) => React.ReactNode;
}

type RowAlignment = "start" | "center" | "nearest";

export interface VirtualRowsApi {
  indexAt: (offset: number) => number;
  /** Measured top of a row. The offset at the item count is the total height. */
  offsetAt: (index: number) => number;
  scrollToIndex: (index: number, align?: RowAlignment) => void;
}

interface RowWindow {
  start: number;
  end: number;
  padTop: number;
  padBottom: number;
  /** Reserve the full list height while replacing one window of rows
   * with another. WebKit can otherwise clamp scrollTop between removing
   * the old rows and growing the spacers, losing the intended position. */
  minHeight: number;
  measureRef: (key: string) => React.RefCallback<HTMLElement>;
}

/** The first index whose row ends after y. */
function firstAfter(offsets: readonly number[], y: number): number {
  let lo = 0;
  let hi = offsets.length - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (offsets[mid + 1] > y) hi = mid;
    else lo = mid + 1;
  }
  return lo;
}

function listOffset(scroller: HTMLElement, list?: HTMLElement | null) {
  return list ? list.getBoundingClientRect().top - scroller.getBoundingClientRect().top + scroller.scrollTop : 0;
}

interface RowLayout {
  items: readonly { key: string }[];
  offsets: readonly number[];
}

/** Prefer the first surviving row when the same neighbours stay in
 * order. Expanding it can move every following row down. If an event
 * itself moved to the front, use its neighbours to hold the viewport. */
function anchorShift(before: RowLayout, after: RowLayout, top: number): number {
  const start = firstAfter(before.offsets, top);
  const shifts: number[] = [];
  let previous = -1;
  let reordered = false;
  // Include the row immediately above the viewport as an ordering
  // reference. The first visible item may itself have jumped ahead of it.
  for (let i = Math.max(0, start - 1); i < Math.min(before.items.length, start + 3); i++) {
    const key = before.items[i].key;
    const j = after.items[i]?.key === key ? i : after.items.findIndex(item => item.key === key);
    if (j < 0) continue;
    if (j < previous) reordered = true;
    previous = j;
    if (i >= start) shifts.push(after.offsets[j] - before.offsets[i]);
  }
  if (!reordered) return shifts[0] ?? 0;
  shifts.sort((a, b) => a - b);
  return shifts[Math.floor(shifts.length / 2)] ?? 0;
}

export function VirtualRows<T extends { key: string }>({
  items, estimate, density, scrollRef, listRef, overscanPx = 600, preserveAnchor = false, apiRef, initialRows = INITIAL_ROWS, children,
}: VirtualRowsInput<T>) {
  const elements = React.useRef(new Map<string, HTMLElement>());
  const observer = React.useRef<ResizeObserver | null>(null);
  const callbacks = React.useRef(new Map<string, React.RefCallback<HTMLElement>>());
  const [version, setVersion] = React.useState(0);
  const layout = React.useRef<RowLayout | null>(null);
  const [viewport, setViewport] = React.useState({ top: 0, height: 0, width: 0, anchor: null as RowLayout | null });
  const atEnd = React.useRef(false);
  const readViewport = React.useRef<(() => void) | null>(null);
  const jump = React.useRef<{ index: number; key: string; top: number; align: RowAlignment } | null>(null);

  React.useEffect(() => {
    const scroller = scrollRef.current;
    if (!scroller) return;
    let lastTop = NaN;
    let lastWidth = 0;
    let lastHeight = 0;
    const read = () => {
      const height = scroller.clientHeight;
      const width = scroller.clientWidth;
      if (!height || !width) return; // Hidden split or a drawer covering the list.
      const top = scroller.scrollTop - listOffset(scroller, listRef?.current);
      // Use some of the overscan before moving the window. Native scrolling
      // between these points doesn't need a React update at all.
      const liveEdge = preserveAnchor && (lastTop > 0) !== (top > 0);
      if (!liveEdge && width === lastWidth && height === lastHeight && Math.abs(top - lastTop) < overscanPx / 3) return;
      lastTop = top;
      lastHeight = height;
      lastWidth = width;
      const anchor = preserveAnchor && top > 0 && !atEnd.current ? layout.current : null;
      setViewport({ top, height, width, anchor });
    };
    const onScroll = () => {
      // ResizeObserver also fires while the estimates settle. Only a
      // scroll can change which edge the reader chose.
      if (jump.current && Math.abs(scroller.scrollTop - jump.current.top) > 1) jump.current = null;
      atEnd.current = scroller.scrollTop > 0 && scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 1;
      read();
    };
    readViewport.current = read;
    read();
    scroller.addEventListener("scroll", onScroll, { passive: true });
    const resize = typeof ResizeObserver === "function" ? new ResizeObserver(read) : null;
    resize?.observe(scroller);
    if (listRef?.current) resize?.observe(listRef.current);
    return () => {
      readViewport.current = null;
      scroller.removeEventListener("scroll", onScroll);
      resize?.disconnect();
    };
  }, [scrollRef, listRef, overscanPx, preserveAnchor]);

  // A different line length or density invalidates off-screen heights too.
  const heights = React.useMemo(() => new Map<string, number>(), [viewport.width, density]);
  React.useEffect(() => {
    if (typeof ResizeObserver !== "function" || !viewport.width) return;
    const rows = new ResizeObserver(entries => {
      let changed = false;
      for (const entry of entries) {
        const element = entry.target as HTMLElement;
        const key = element.dataset.virtualKey;
        if (key === undefined || elements.current.get(key) !== element) continue;
        const height = entry.borderBoxSize?.[0]?.blockSize ?? element.getBoundingClientRect().height;
        if (height > 0 && heights.get(key) !== height) {
          heights.set(key, height);
          changed = true;
        }
      }
      if (changed) setVersion(value => value + 1);
    });
    observer.current = rows;
    for (const element of elements.current.values()) rows.observe(element);
    return () => {
      rows.disconnect();
      observer.current = null;
    };
  }, [heights, viewport.width]);

  const measureRef = React.useCallback((key: string) => {
    const existing = callbacks.current.get(key);
    if (existing) return existing;
    const callback: React.RefCallback<HTMLElement> = element => {
      const previous = elements.current.get(key);
      if (previous) observer.current?.unobserve(previous);
      if (element) {
        element.dataset.virtualKey = key;
        elements.current.set(key, element);
        callbacks.current.set(key, callback);
        observer.current?.observe(element);
      } else {
        elements.current.delete(key);
        callbacks.current.delete(key);
      }
    };
    return callback;
  }, []);

  React.useEffect(() => {
    // Drop measurements for expired history without scanning on scroll.
    if (heights.size <= Math.max(256, items.length)) return;
    const keys = new Set(items.map(item => item.key));
    for (const key of heights.keys()) if (!keys.has(key)) heights.delete(key);
  }, [items, heights]);

  const offsets = React.useMemo(() => {
    const result = [0];
    for (const item of items) {
      result.push(result[result.length - 1] + (heights.get(item.key) ?? estimate(item)));
    }
    return result;
  }, [items, heights, estimate, version]);
  const count = items.length;
  const total = offsets[count];

  // Shift the rendered window before the commit, so even a burst longer
  // than the overscan does not unmount the focused row. The next viewport
  // reading takes a fresh snapshot, including any measured row heights.
  const shift = viewport.anchor ? anchorShift(viewport.anchor, { items, offsets }, viewport.top) : 0;
  const applied = React.useRef({ viewport, shift: 0 });
  React.useLayoutEffect(() => {
    if (!preserveAnchor) return;
    layout.current = { items, offsets };
    const delta = shift - (applied.current.viewport === viewport ? applied.current.shift : 0);
    applied.current = { viewport, shift };
    const node = scrollRef.current;
    if (delta && !jump.current && !atEnd.current && node && node.scrollTop > 0) node.scrollTop += delta;
  }, [items, offsets, preserveAnchor, viewport, shift, scrollRef]);

  // Jumping into unmeasured, wrapped rows first uses estimated offsets. Keep
  // the chosen row aligned as those estimates settle, until the reader
  // scrolls or a different item takes its place.
  const scrollToIndex = React.useCallback<VirtualRowsApi["scrollToIndex"]>((index, align = "start") => {
    const scroller = scrollRef.current;
    if (!scroller || !count) return;
    const i = Math.max(0, Math.min(count - 1, index));
    const height = offsets[i + 1] - offsets[i];
    const top = offsets[i] + listOffset(scroller, listRef?.current);
    // Nearest keeps the viewport still while moving among visible options.
    // For rows taller than the viewport, show the start of the row.
    const spare = align === "start" ? 0 : Math.max(0, scroller.clientHeight - height);
    const before = scroller.scrollTop;
    const target = align === "center" ? top - spare / 2
      : align === "nearest" ? Math.min(top, Math.max(before, top - spare)) : top;
    scroller.scrollTop = Math.max(0, target);
    const actual = scroller.scrollTop;
    jump.current = { index: i, key: items[i].key, align, top: actual };
    atEnd.current = false;
    // Mount a distant keyboard target in this update. Waiting for the
    // scroll event can send the next arrow or Enter to the old row.
    if (actual !== before) readViewport.current?.();
  }, [count, offsets, items, scrollRef, listRef]);

  React.useLayoutEffect(() => {
    const scroller = scrollRef.current;
    const target = jump.current;
    if (target && scroller) {
      // A render can temporarily clamp scrollTop while replacing estimated
      // heights with measured rows. Only the scroll listener cancels a jump
      // for reader input. Reapply it when a new window mounts, too.
      if (target.key !== items[target.index]?.key) {
        jump.current = null;
      } else {
        scrollToIndex(target.index, target.align);
      }
    } else if (atEnd.current && scroller && scroller.scrollTop > 0) {
      scroller.scrollTop = scroller.scrollHeight;
    }
  }, [scrollToIndex, items, scrollRef, viewport]);

  React.useImperativeHandle(apiRef, () => ({
    indexAt: offset => firstAfter(offsets, Math.max(0, offset)),
    offsetAt: index => offsets[Math.max(0, Math.min(offsets.length - 1, index))]!,
    scrollToIndex,
  }), [offsets, scrollToIndex]);

  const top = Math.min(viewport.top + shift, Math.max(0, total - viewport.height));
  const start = viewport.height > 0 ? firstAfter(offsets, Math.max(0, top - overscanPx)) : 0;
  const end = viewport.height > 0
    ? Math.min(count, firstAfter(offsets, Math.max(0, top + viewport.height + overscanPx)) + 1)
    : Math.min(count, initialRows);
  return children({ start, end, padTop: offsets[start], padBottom: Math.max(0, total - offsets[end]), minHeight: total, measureRef });
}
