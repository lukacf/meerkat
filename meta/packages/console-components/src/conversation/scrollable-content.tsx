import { useEffect, useLayoutEffect, useRef, type HTMLAttributes } from "react";

// A clipped result, table or code sample needs its own keyboard scroll
// target. Do not make readers tab through every short snippet in a turn.
let resize: ResizeObserver | undefined;
function useScrollTarget<T extends HTMLElement>(content: unknown, clipped = false) {
  const ref = useRef<T>(null);
  useEffect(() => {
    const node = ref.current;
    if (!node) return;
    // A skipped content-visibility subtree can report no overflow even
    // when the text will scroll. Don't force layout to decide focusability.
    if (clipped || typeof ResizeObserver === "undefined") {
      node.tabIndex = 0;
      return;
    }
    resize ??= new ResizeObserver(entries => {
      for (const { target } of entries) {
        if (target.scrollHeight > target.clientHeight + 1 || target.scrollWidth > target.clientWidth + 1) {
          target.setAttribute("tabindex", "0");
        } else {
          target.removeAttribute("tabindex");
        }
      }
    });
    // Re-observe when the content changes. A longer line can overflow
    // without changing the box observed by ResizeObserver.
    resize.observe(node);
    return () => resize?.unobserve(node);
  }, [content, clipped]);
  return ref;
}

export function ScrollablePre(props: HTMLAttributes<HTMLPreElement>) {
  // Tool output preserves hard line breaks at 11px and caps at 200px.
  // Only defer wrapping when those breaks alone guarantee the capped height.
  // A huge single result can stall a scroll for a frame on first reveal.
  // Measure those eagerly, spreading the smaller ones over their first visits.
  const clipped = props.className === "cc-tool-call__pre" && typeof props.children === "string"
    && props.children.length <= 128 * 1024 && props.children.split("\n", 33).length === 33;
  const ref = useScrollTarget<HTMLPreElement>(props.children, clipped);
  useLayoutEffect(() => {
    const node = ref.current;
    if (!node || !clipped) return;
    // Once visited, keep the ordinary text layout and inner scroll position
    // across subsequent visits. The transcript still parks entire turns.
    const clear = () => {
      node.removeAttribute("data-clipped-lines");
      node.removeEventListener("contentvisibilityautostatechange", reveal);
    };
    const reveal = (event: Event) => {
      if (!(event as ContentVisibilityAutoStateChangeEvent).skipped) clear();
    };
    node.addEventListener("contentvisibilityautostatechange", reveal);
    node.setAttribute("data-clipped-lines", "");
    return clear;
  }, [ref, clipped]);
  return <pre ref={ref} {...props} />;
}

export function TableWrap(props: HTMLAttributes<HTMLDivElement>) {
  return <div ref={useScrollTarget<HTMLDivElement>(props.children)} className="cc-rich-table-wrap" {...props} />;
}
