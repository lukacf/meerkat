import React from "react";
import { Icon } from "../icon";
import { transcriptMatchRanges } from "../lib/transcript-find";

const FIND_HIGHLIGHT = "transcript-find";

// CSS highlights are document-wide. Own just this pane's ranges so a
// second pane opening or closing Find leaves its neighbour's match intact.
export type FindJump = (rowId: string, offset?: number) => void;

function highlightRow(body: HTMLElement, rowId: string, query: string, onJump?: FindJump): (() => void) | null {
  const row = [...body.querySelectorAll<HTMLElement>("[data-conversation-row-id]")]
    .find((candidate) => candidate.dataset.conversationRowId === rowId);
  if (!row || row.closest("[hidden]")) return null;
  if (!onJump) {
    // All earlier-history rows are mounted. Only scroll the dialog body.
    body.scrollTop += row.getBoundingClientRect().top - body.getBoundingClientRect().top - 12;
  }
  const ranges = transcriptMatchRanges(row, query);

  // The controller reveals the message. Centre its first occurrence if
  // needed, without scrolling a parent pane or the host document.
  const first = ranges[0];
  if (!first) return () => {};
  let rect = first.getBoundingClientRect?.();
  if (rect?.height) {
    // A tool result scrolls independently. Its clipped text can be thousands
    // of pixels outside the box. Reveal it there first, then measure again
    // after the browser clamps the inner scroll at either end.
    const tool = first.startContainer.parentElement?.closest<HTMLElement>("pre.cc-tool-call__pre");
    if (tool && tool.clientHeight && tool.scrollHeight > tool.clientHeight) {
      const top = tool.getBoundingClientRect().top + tool.clientTop;
      if (rect.top < top || rect.bottom > top + tool.clientHeight) {
        tool.scrollTop += rect.top - top - Math.max(0, (tool.clientHeight - rect.height) / 2);
        rect = first.getBoundingClientRect();
      }
    }
    const viewport = body.getBoundingClientRect();
    if (rect.top < viewport.top || rect.bottom > viewport.bottom) {
      const centre = Math.max(0, (viewport.height - rect.height) / 2);
      if (onJump) onJump(rowId, centre - (rect.top - row.getBoundingClientRect().top));
      else body.scrollTop += rect.top - viewport.top - centre;
    }
    const wrapper = first.startContainer.parentElement?.closest<HTMLElement>(".cc-rich-table-wrap");
    if (wrapper && wrapper.scrollWidth > wrapper.clientWidth) {
      const table = wrapper.getBoundingClientRect();
      if (rect.left < table.left || rect.right > table.right) {
        wrapper.scrollLeft += rect.left - table.left - Math.max(0, (table.width - rect.width) / 2);
      }
    }
  }
  if (!globalThis.CSS?.highlights || typeof Highlight === "undefined") return () => {};
  const highlights = CSS.highlights.get(FIND_HIGHLIGHT) ?? new Highlight();
  for (const range of ranges) highlights.add(range);
  CSS.highlights.set(FIND_HIGHLIGHT, highlights);
  return () => {
    for (const range of ranges) highlights.delete(range);
    if (!highlights.size && CSS.highlights.get(FIND_HIGHLIGHT) === highlights) CSS.highlights.delete(FIND_HIGHLIGHT);
  };
}

/** Shared navigation and highlighting for the virtual live transcript and
 * the read-only history page. Searching the current page is always local. */
export function TranscriptFindBar({
  identity, query, onChange, find, bodyRef, onJump, onClose, action,
  page, loading, inputRef,
}: {
  identity?: string;
  query: string;
  onChange: (value: string) => void;
  find: (query: string) => string[];
  bodyRef: React.RefObject<HTMLDivElement | null>;
  onJump?: FindJump;
  onClose?: () => void;
  action?: React.ReactNode;
  page?: string;
  loading?: boolean;
  inputRef?: React.RefObject<HTMLInputElement | null>;
}) {
  const label = identity ? "Find in transcript" : "Find on this page";
  const deferredQuery = React.useDeferredValue(query);
  const matches = React.useMemo(() => find(deferredQuery), [find, deferredQuery]);
  // Start at the newest result, then stay on that message as older
  // pages arrive or a new answer begins matching the same query.
  const [selection, select] = React.useState<{ page?: string; id: string } | null>(null);
  const chosen = selection?.page === page ? selection?.id : null;
  const [visit, revisit] = React.useReducer((count: number) => count + 1, 0);
  const chosenAt = chosen ? matches.indexOf(chosen) : -1;
  const current = chosenAt >= 0 ? chosenAt : chosen && matches.length ? 0 : matches.length - 1;
  const target = matches[current] ?? null;
  React.useEffect(() => {
    if (target && target !== chosen && deferredQuery === query) select({ id: target, page });
  }, [target, chosen, deferredQuery, query, page]);
  React.useEffect(() => {
    if (!target || deferredQuery !== query) return;
    onJump?.(target);
    // The jump can mount (or reveal) the row a few frames later.
    let frames = 0;
    let handle = 0;
    let clear: (() => void) | null = null;
    const tryHighlight = () => {
      const body = bodyRef.current;
      if (!body) return;
      clear = highlightRow(body, target, deferredQuery, onJump);
      if (!clear && ++frames < 30) handle = window.requestAnimationFrame(tryHighlight);
    };
    handle = window.requestAnimationFrame(tryHighlight);
    // Reflow can move the matched words within a long message, even if
    // the row itself stayed anchored. Follow that occurrence on resize
    // only until the reader takes over navigation.
    const body = bodyRef.current;
    let size = "";
    const resize = body && typeof ResizeObserver !== "undefined" ? new ResizeObserver(([entry]) => {
      if (!entry || !entry.contentRect.width || !entry.contentRect.height) return;
      const next = entry.contentRect.width + "/" + entry.contentRect.height;
      const changed = size && next !== size;
      size = next;
      if (!changed || !clear) return;
      window.cancelAnimationFrame(handle);
      clear();
      clear = null;
      frames = 0;
      handle = window.requestAnimationFrame(tryHighlight);
    }) : null;
    const release = () => resize?.disconnect();
    const gestures = ["pointerdown", "wheel", "keydown", "touchstart"];
    if (resize && body) {
      resize.observe(body);
      for (const gesture of gestures) body.addEventListener(gesture, release, { passive: true });
    }
    return () => {
      release();
      for (const gesture of gestures) body?.removeEventListener(gesture, release);
      window.cancelAnimationFrame(handle);
      clear?.();
    };
  }, [bodyRef, target, deferredQuery, query, onJump, visit, page]);
  const step = (delta: number) => {
    if (!matches.length || deferredQuery !== query) return;
    if (matches.length === 1) revisit();
    else select({ page, id: matches[(current + delta + matches.length) % matches.length] });
  };
  const pending = !!loading || deferredQuery !== query;
  const count = matches.length ? `${current + 1} of ${matches.length}`
    : action ? "No matches here" : "No matches";
  return (
    <div className="conv__find" role="search" aria-label={label}>
      <div className="conv__find-query">
        <input
          aria-label={label}
          autoFocus={!!identity}
          ref={inputRef}
          data-testid={identity ? `chat-find:${identity}` : undefined}
          onChange={(event) => { select(null); onChange(event.target.value); }}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing || event.keyCode === 229) return;
            if (event.key === "Enter") { event.preventDefault(); step(event.shiftKey ? -1 : 1); }
            if (event.key === "Escape" && onClose) { event.preventDefault(); onClose(); }
          }}
          placeholder={label}
          type="search"
          value={query}
        />
        <span aria-live="polite" className="conv__find-count" data-testid={identity ? `chat-find-count:${identity}` : undefined}>
          {query.trim() && !pending ? count : ""}
        </span>
      </div>
      <div className="conv__find-actions">
        <button aria-label="Previous match" title="Previous match (Shift + Enter)" disabled={!matches.length || pending} onClick={() => step(-1)} type="button">
          <Icon name="i-arrow-right" className="conv__find-up" />
        </button>
        <button aria-label="Next match" title="Next match (Enter)" disabled={!matches.length || pending} onClick={() => step(1)} type="button">
          <Icon name="i-arrow-right" className="conv__find-down" />
        </button>
        {action}
        {onClose && <button aria-label="Close find" title="Close find (Esc)" onClick={onClose} type="button"><Icon name="i-close" /></button>}
      </div>
    </div>
  );
}
