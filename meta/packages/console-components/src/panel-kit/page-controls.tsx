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

/** A range that doubles as a page selector, so the last page is one
 * action away on both touch and keyboard. */
export function RangePager({ range, label, onChange }: {
  range: ReturnType<typeof pageRange>;
  label: string;
  onChange: (index: number) => void;
}) {
  const { index, total, start, end, size, count } = range;
  if (total < 2) return null;
  return (
    <PageControls index={index} total={total} label={label} onChange={onChange}>
      <label>
        {start + 1}–{end} of {count}
        <KitGlyph name="chevron" />
        <select aria-label={`Select range of ${label}`} value={index} onChange={event => onChange(Number(event.target.value))}>
          {Array.from({ length: total }, (_, i) => (
            <option key={i} value={i}>{i * size + 1}–{Math.min((i + 1) * size, count)}</option>
          ))}
        </select>
      </label>
    </PageControls>
  );
}
