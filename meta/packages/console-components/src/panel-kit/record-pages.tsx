import React from "react";
import { FilterBar } from "./filter-bar";
import { Toolbar } from "./toolbar";
import { plural } from "./format";
import { RangePager, pageRange } from "./page-controls";

/** Only look at the fields shown or identified in the list. Never search a
 * whole payload: a hit on a hidden field would be impossible to explain. */
export function filterWords<T>(items: readonly T[], query: string, describe: (item: T) => string) {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return items;
  return items.filter(item => {
    const label = describe(item).toLowerCase();
    return words.every(word => label.includes(word));
  });
}

/** Keep the search and page inside the section they affect. A panel can
 * also contain unrelated notices or decisions above and below that list. */
export function useRecordPages<T>(
  items: readonly T[], describe: (item: T) => string,
  { size, label, testId, placeholder, searchable, action, keepVisible }: {
    size: number; label: string; testId: string; placeholder?: string; searchable?: boolean;
    action?: React.ReactNode;
    /** Keep the active card mounted when a live refresh shifts its index. */
    keepVisible?: (item: T) => boolean;
  },
) {
  const [query, setQuery] = React.useState("");
  const [page, setPage] = React.useState(0);
  const section = React.useRef<HTMLDivElement>(null);
  const matches = React.useMemo(() => filterWords(items, query, describe), [items, query, describe]);
  const focused = keepVisible ? matches.findIndex(keepVisible) : -1;
  const range = pageRange(matches.length, size, focused >= 0 ? Math.floor(focused / size) : page);
  if (focused >= 0 && range.index !== page) setPage(range.index);
  const reveal = React.useCallback((index: number) => {
    setQuery("");
    setPage(Math.floor(index / size));
  }, [size]);
  const change = (index: number, value = query) => {
    setPage(index);
    setQuery(value);
    const root = section.current;
    const scroller = root?.closest(".cc-drawer, .cc-drawer-layout__main, .cc-panel__body, [data-record-scroll]");
    // Only rewind if the reader scrolled past the start of this list.
    if (root && scroller) {
      const pinned = scroller.hasAttribute("data-pinned-heading")
        ? scroller.querySelector(".cc-drawer__head")?.getBoundingClientRect().height ?? 0 : 0;
      const offset = root.getBoundingClientRect().top - scroller.getBoundingClientRect().top - pinned;
      if (offset < 0) scroller.scrollTop += offset;
    }
  };
  const filters = searchable || items.length > Math.min(8, size) || query ? (
    <FilterBar
      className="record-pages__filters" ariaLabel={label}
      search={{ label: `Search ${label}`, placeholder, value: query, onChange: value => change(0, value), testId }}
    >
      {range.total > 1 ? (
        <RangePager range={range} label={label} onChange={change} />
      ) : (
        <span className="record-pages__count" role="status">
          {query ? plural(matches.length, "match", "matches") : `${matches.length} ${label}`}
        </span>
      )}
      {action}
    </FilterBar>
  ) : action ? <Toolbar>{action}</Toolbar> : null;
  const visible = React.useMemo(() => matches.slice(range.start, range.end), [matches, range.start, range.end]);
  return { section, filters, range, reveal, matches, visible, query, goToPage: setPage };
}
