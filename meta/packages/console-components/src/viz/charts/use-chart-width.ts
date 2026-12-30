import { useEffect, useRef, useState, type RefObject } from "react";

/** Measure the plot's available space, keeping the last usable width
 * while a tab is hidden. Chart containers have no padding or border. */
export function useChartWidth<T extends HTMLElement = HTMLDivElement>(
  fallback: number,
  enabled = true,
): [RefObject<T | null>, number] {
  const ref = useRef<T | null>(null);
  const [width, setWidth] = useState(fallback);
  useEffect(() => {
    const element = ref.current;
    if (!element || !enabled) return;
    const measure = (value: number) => {
      const next = Math.round(value);
      if (next > 0) setWidth(next);
    };
    if (typeof ResizeObserver === "undefined") {
      measure(element.getBoundingClientRect().width);
      return;
    }
    const observer = new ResizeObserver(([entry]) => {
      if (entry) measure(entry.contentRect.width);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [enabled]);
  return [ref, width];
}
