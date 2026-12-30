import React from "react";
import type { TurnWindow } from "./transcript-window";

/** Track real turns in the viewport. A jump can land inside a spacer
 * for one frame before the requested turns mount. Keep the last reading
 * during the handoff instead of highlighting the nearest offscreen row. */
export function useVisibleTurns(
  bodyRef: React.RefObject<HTMLElement | null>, enabled: boolean, slots: TurnWindow["slots"],
) {
  const [indexes, setIndexes] = React.useState<number[]>([]);
  const sync = React.useRef<(() => void) | null>(null);
  React.useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!enabled || !body) return;
    const observed = new Set<HTMLElement>();
    const visible = new Set<HTMLElement>();
    let last: number[] = [];
    const publish = () => {
      if (!visible.size) return;
      const next = Array.from(visible, node => Number(node.dataset.chatTurnIndex)).sort((a, b) => a - b);
      if (last.length === next.length && last.every((value, i) => value === next[i])) return;
      last = next;
      setIndexes(next);
    };
    const observer = typeof IntersectionObserver === "undefined" ? null : new IntersectionObserver(entries => {
      for (const entry of entries) {
        const node = entry.target as HTMLElement;
        if (!observed.has(node)) continue;
        if (entry.isIntersecting) visible.add(node);
        else visible.delete(node);
      }
      publish();
    }, { root: body });

    let frame = 0;
    const measure = () => {
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        const viewport = body.getBoundingClientRect();
        visible.clear();
        for (const node of observed) {
          const rect = node.getBoundingClientRect();
          if (rect.top <= viewport.bottom && rect.bottom >= viewport.top) visible.add(node);
        }
        publish();
      });
    };
    if (!observer) {
      body.addEventListener("scroll", measure);
      window.addEventListener("resize", measure);
    }
    sync.current = () => {
      for (const node of observed) {
        if (node.parentElement === body && !node.hidden) continue;
        observer?.unobserve(node);
        observed.delete(node);
        visible.delete(node);
      }
      for (const node of Array.from(body.children)) {
        if (!(node instanceof HTMLElement) || !node.dataset.chatTurnIndex || node.hidden || observed.has(node)) continue;
        observed.add(node);
        observer?.observe(node);
      }
      // A prepend or trim renumbers even the turns that stayed visible.
      if (observer) publish();
      else measure();
    };
    return () => {
      sync.current = null;
      observed.clear();
      visible.clear();
      observer?.disconnect();
      if (frame) cancelAnimationFrame(frame);
      body.removeEventListener("scroll", measure);
      window.removeEventListener("resize", measure);
    };
  }, [bodyRef, enabled]);
  React.useLayoutEffect(() => sync.current?.(), [enabled, slots]);
  return indexes;
}
