import type { ReactNode } from "react";
import { IconButton } from "./button";
import { KitGlyph } from "./glyphs";

/** Keep the same two target positions when changing pages, including
 * at the ends. A keyboard user can reverse direction without losing focus. */
export function PageControls({ index, total, onChange, label, children }: {
  index: number;
  total: number;
  onChange: (index: number) => void;
  label: string;
  children: ReactNode;
}) {
  return (
    <div className="cc-pages" role="group" aria-label={label}>
      <IconButton quiet glyph="chevron" label={`Previous ${label}`} aria-disabled={index <= 0}
        onClick={() => { if (index > 0) onChange(index - 1); }} />
      <span className="cc-pages__range" aria-live="polite" aria-atomic="true">{children}</span>
      <IconButton quiet glyph="chevron" label={`Next ${label}`} aria-disabled={index + 1 >= total}
        onClick={() => { if (index + 1 < total) onChange(index + 1); }} />
    </div>
  );
}

/** Clamp a zero-based page, including when a live collection shrinks. */
export function pageRange(count: number, size: number, requested: number) {
  const total = Math.ceil(count / size);
  const index = Math.max(0, Math.min(requested, total - 1));
  const start = index * size;
  return { index, total, start, end: Math.min(start + size, count), count, size };
}

/** Variable page boundaries let a heading travel with its rows. */
export function groupedPageRange(pages: readonly { start: number; end: number }[], requested: number) {
  const total = pages.length;
  const index = Math.max(0, Math.min(requested, total - 1));
  const { start = 0, end = 0 } = pages[index] ?? {};
  return { index, total, start, end, count: pages[total - 1]?.end ?? 0, pages };
}

/** A range that doubles as a page selector, so the last page is one
 * action away on both touch and keyboard. */
export function RangePager({ range, label, onChange }: {
  range: ReturnType<typeof pageRange> | ReturnType<typeof groupedPageRange>;
  label: string;
  onChange: (index: number) => void;
}) {
  const { index, total, start, end, count } = range;
  if (total < 2) return null;
  return (
    <PageControls index={index} total={total} label={label} onChange={onChange}>
      <label>
        {(start + 1).toLocaleString()}–{end.toLocaleString()} of {count.toLocaleString()}
        <KitGlyph name="chevron" />
        <select aria-label={`Select range of ${label}`} value={index} onChange={event => onChange(Number(event.target.value))}>
          {Array.from({ length: total }, (_, i) => {
            const row = "pages" in range ? range.pages[i] : pageRange(count, range.size, i);
            return <option key={i} value={i}>{(row.start + 1).toLocaleString()}–{row.end.toLocaleString()}</option>;
          })}
        </select>
      </label>
    </PageControls>
  );
}
