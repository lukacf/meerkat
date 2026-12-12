import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

const STRIP_FADE = 24;

/** Show an edge fade only while there are more controls beyond it. Keep
 * keyboard focus and the selected control visible across width changes. */
export function useOverflowStrip<T extends HTMLElement>(
  count: number,
  active?: string,
  activeSelector?: string,
) {
  const listRef = useRef<T | null>(null);
  const [fade, setFade] = useState({ start: false, end: false });
  const updateFade = useCallback(() => {
    const list = listRef.current;
    if (!list) return;
    const max = list.scrollWidth - list.clientWidth;
    const next = { start: max > 1 && list.scrollLeft > 1, end: max > 1 && list.scrollLeft < max - 1 };
    setFade((previous) => (previous.start === next.start && previous.end === next.end ? previous : next));
  }, []);
  // Scrolls the strip (never the page) so the active control is wholly in view,
  // clear of the edge fade.
  const revealActive = useCallback(() => {
    const list = listRef.current;
    if (!list) return;
    const item = activeSelector && list.querySelector<HTMLElement>(activeSelector);
    if (item && list.scrollWidth > list.clientWidth + 1) {
      const box = list.getBoundingClientRect();
      const rect = (item.closest("[data-tab-item]") ?? item).getBoundingClientRect();
      const left = rect.left - box.left + list.scrollLeft;
      const right = left + rect.width;
      const view = list.clientWidth;
      if (left - STRIP_FADE < list.scrollLeft) list.scrollLeft = Math.max(0, left - STRIP_FADE);
      else if (right + STRIP_FADE > list.scrollLeft + view) list.scrollLeft = Math.min(list.scrollWidth - view, right + STRIP_FADE - view);
    }
    updateFade();
  }, [activeSelector, updateFade]);
  useLayoutEffect(() => {
    if (count) revealActive();
  }, [active, count, revealActive]);
  useEffect(() => {
    const list = listRef.current;
    if (!list || !count) return undefined;
    const view = list.ownerDocument.defaultView;
    // Mouse wheels can reach controls offscreen without a horizontal trackpad.
    const onWheel = (event: WheelEvent) => {
      if (event.ctrlKey || event.shiftKey || event.deltaX || !event.deltaY || list.scrollWidth <= list.clientWidth) return;
      const before = list.scrollLeft;
      list.scrollLeft += event.deltaY * (event.deltaMode === 1 ? 16 : 1);
      if (list.scrollLeft !== before) event.preventDefault();
    };
    list.addEventListener("wheel", onWheel, { passive: false });
    list.addEventListener("scroll", updateFade, { passive: true });
    const observer = typeof ResizeObserver !== "undefined" ? new ResizeObserver(() => revealActive()) : null;
    if (observer) {
      observer.observe(list);
      // A new count, a new workspace title or a late font can move the
      // active control while the strip itself stays exactly the same width.
      for (const item of Array.from(list.children)) observer.observe(item);
    } else view?.addEventListener("resize", revealActive);
    return () => {
      list.removeEventListener("wheel", onWheel);
      list.removeEventListener("scroll", updateFade);
      observer?.disconnect();
      view?.removeEventListener("resize", revealActive);
    };
  }, [count, revealActive, updateFade]);
  return {
    ref: listRef,
    "data-fade-start": fade.start ? "" : undefined,
    "data-fade-end": fade.end ? "" : undefined,
  };
}
