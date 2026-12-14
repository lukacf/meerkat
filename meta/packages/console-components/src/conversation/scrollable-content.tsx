import { useEffect, useRef, type HTMLAttributes } from "react";

// A clipped result, table or code sample needs its own keyboard scroll
// target. Do not make readers tab through every short snippet in a turn.
let resize: ResizeObserver | undefined;
function useScrollTarget<T extends HTMLElement>(content: unknown) {
  const ref = useRef<T>(null);
  useEffect(() => {
    const node = ref.current;
    if (!node) return;
    if (typeof ResizeObserver === "undefined") {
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
  }, [content]);
  return ref;
}

export function ScrollablePre(props: HTMLAttributes<HTMLPreElement>) {
  return <pre ref={useScrollTarget<HTMLPreElement>(props.children)} {...props} />;
}

export function TableWrap(props: HTMLAttributes<HTMLDivElement>) {
  return <div ref={useScrollTarget<HTMLDivElement>(props.children)} className="cc-rich-table-wrap" {...props} />;
}
