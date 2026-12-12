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
  initialRows?: number;
  apiRef?: React.Ref<VirtualRowsApi>;
  children: (window: RowWindow) => React.ReactNode;
}

export interface VirtualRowsApi {
  indexAt: (offset: number) => number;
  scrollToIndex: (index: number, align?: "start" | "center") => void;
}

interface RowWindow {
  start: number;
  end: number;
  padTop: number;
  padBottom: number;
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

export function VirtualRows<T extends { key: string }>({
  items, estimate, density, scrollRef, listRef, overscanPx = 600, apiRef, initialRows = INITIAL_ROWS, children,
}: VirtualRowsInput<T>) {
  const elements = React.useRef(new Map<string, HTMLElement>());
  const observer = React.useRef<ResizeObserver | null>(null);
  const callbacks = React.useRef(new Map<string, React.RefCallback<HTMLElement>>());
  const [version, setVersion] = React.useState(0);
  const [viewport, setViewport] = React.useState({ top: 0, height: 0, width: 0 });
  const atEnd = React.useRef(false);
  const jump = React.useRef<{ index: number; key: string; top: number; align: "start" | "center" } | null>(null);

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
      if (width === lastWidth && height === lastHeight && Math.abs(top - lastTop) < overscanPx / 3) return;
      lastTop = top;
      lastHeight = height;
      lastWidth = width;
      setViewport({ top, height, width });
    };
    const onScroll = () => {
      // ResizeObserver also fires while the estimates settle. Only a
      // scroll can change which edge the reader chose.
      if (jump.current && Math.abs(scroller.scrollTop - jump.current.top) > 1) jump.current = null;
      atEnd.current = scroller.scrollTop > 0 && scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 1;
      read();
    };
    read();
    scroller.addEventListener("scroll", onScroll, { passive: true });
    const resize = typeof ResizeObserver === "function" ? new ResizeObserver(read) : null;
    resize?.observe(scroller);
    if (listRef?.current) resize?.observe(listRef.current);
    return () => {
      scroller.removeEventListener("scroll", onScroll);
      resize?.disconnect();
    };
  }, [scrollRef, listRef, overscanPx]);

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

  // Jumping into unmeasured, wrapped rows first uses estimated offsets. Keep
  // the chosen row aligned as those estimates settle, until the reader
  // scrolls or a different item takes its place.
  const scrollToIndex = React.useCallback<VirtualRowsApi["scrollToIndex"]>((index, align = "start") => {
    const scroller = scrollRef.current;
    if (!scroller || !count) return;
    const i = Math.max(0, Math.min(count - 1, index));
    const height = offsets[i + 1] - offsets[i];
    const top = offsets[i] + listOffset(scroller, listRef?.current);
    const target = align === "center" ? top - Math.max(0, (scroller.clientHeight - height) / 2) : top;
    scroller.scrollTop = Math.max(0, target);
    jump.current = { index: i, key: items[i].key, align, top: scroller.scrollTop };
    atEnd.current = false;
  }, [count, offsets, items, scrollRef, listRef]);

  React.useLayoutEffect(() => {
    const scroller = scrollRef.current;
    const target = jump.current;
    if (target && scroller) {
      if (target.key !== items[target.index]?.key || Math.abs(scroller.scrollTop - target.top) > 1) {
        jump.current = null;
      } else {
        scrollToIndex(target.index, target.align);
      }
    } else if (atEnd.current && scroller && scroller.scrollTop > 0) {
      scroller.scrollTop = scroller.scrollHeight;
    }
  }, [scrollToIndex, items, scrollRef, viewport.height]);

  React.useImperativeHandle(apiRef, () => ({
    indexAt: offset => firstAfter(offsets, Math.max(0, offset)),
    scrollToIndex,
  }), [offsets, scrollToIndex]);

  const top = Math.min(viewport.top, Math.max(0, total - viewport.height));
  const start = viewport.height > 0 ? firstAfter(offsets, Math.max(0, top - overscanPx)) : 0;
  const end = viewport.height > 0
    ? Math.min(count, firstAfter(offsets, Math.max(0, top + viewport.height + overscanPx)) + 1)
    : Math.min(count, initialRows);
  return children({ start, end, padTop: offsets[start], padBottom: Math.max(0, total - offsets[end]), measureRef });
}
