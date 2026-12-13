import { useEffect, useRef, type ReactNode } from "react";

import { cx } from "./cx";
import { KitGlyph, type KitGlyphName } from "./glyphs";
import { useOverflowStrip } from "./overflow-strip";
import { StripSteps } from "./strip-steps";
import { StatusMark } from "./status-mark";
import { SearchField } from "./toolbar";
import type { Tone } from "./tone";

export interface FilterChipProps {
  label: ReactNode;
  count?: number | string | null;
  pressed: boolean;
  onToggle: (pressed: boolean) => void;
  /** A status filter carries its tone's mark ("Blocked" warn). */
  tone?: Tone;
  /** A kind filter carries its glyph (memory kinds). */
  glyph?: KitGlyphName;
  /** The accessible name when the label is not plain text. */
  ariaLabel?: string;
  testId?: string;
  className?: string;
}

/** A toggle pill with a count (spec A3.11): "Blocked 2", "Mine". */
export function FilterChip({ label, count, pressed, onToggle, tone, glyph, ariaLabel, testId, className }: FilterChipProps) {
  return (
    <button
      type="button"
      className={cx("cc-filter-chip", pressed && "is-pressed", className)}
      aria-pressed={pressed}
      aria-label={ariaLabel}
      data-tone={tone}
      data-testid={testId}
      onClick={() => onToggle(!pressed)}
    >
      {tone ? <StatusMark tone={tone} /> : glyph ? <KitGlyph name={glyph} className="cc-filter-chip__glyph" /> : null}
      <span className="cc-filter-chip__label">{label}</span>
      {count !== null && count !== undefined && count !== "" ? <span className="cc-count">{typeof count === "number" ? count.toLocaleString() : count}</span> : null}
    </button>
  );
}

export interface FilterBarSearch {
  /** The input's accessible name ("Search agents"). */
  label: string;
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  testId?: string;
}

/**
 * The filter row under a panel's header or tabs (spec A3.11): a search
 * field ("/" focuses it while focus is in the panel), then filter chips,
 * then a quiet Clear that shows only while something is not default. The
 * filters scope everything below them. On small screens the search shares
 * a row with Clear, keeping the filters accessible while entering a query.
 */
export function FilterBar({
  search,
  chips,
  onClear,
  clearLabel = "Clear",
  clearTestId,
  modified: modifiedProp,
  afterSearch,
  ariaLabel = "Filters",
  className,
  testId,
  children,
}: {
  search?: FilterBarSearch;
  /** Keep a disclosure alongside Search and before the filters it opens. */
  afterSearch?: ReactNode;
  chips?: ReadonlyArray<FilterChipProps & { key?: string }>;
  /** Restores the defaults; Clear shows while anything differs. */
  onClear?: () => void;
  clearLabel?: string;
  clearTestId?: string;
  /** Whether anything differs from the default; by default a search text
   * or a pressed chip. */
  modified?: boolean;
  ariaLabel?: string;
  className?: string;
  testId?: string;
  /** More controls at the end (a scope select, a sort). */
  children?: ReactNode;
}) {
  const rootRef = useRef<HTMLDivElement | null>(null);
  const pressed = chips?.filter(chip => chip.pressed);
  const selected = pressed?.length === 1 ? pressed[0] : null;
  const chipStrip = useOverflowStrip<HTMLSpanElement>(
    chips?.length ?? 0, selected?.testId ?? selected?.ariaLabel ?? String(selected?.label ?? ""),
    selected ? '[aria-pressed="true"]' : undefined,
  );
  const hasSearch = Boolean(search);
  const modified = modifiedProp ?? Boolean((search && search.value) || chips?.some((chip) => chip.pressed));
  useEffect(() => {
    const root = rootRef.current;
    if (!root || !hasSearch) return undefined;
    // Let the key bubble out from the list being read. Its own search
    // gets first refusal, even if a different filter mounted first. A
    // drawer and the panel behind it are separate search areas.
    const area = (node: Element) => node.closest("[data-search-scope]")
      ?? node.closest(".cc-drawer-layout__drawer")
      ?? node.closest(".cc-drawer, .cc-panel") ?? node.ownerDocument;
    const scope = area(root);
    const listeners = new Set<EventTarget>([scope, root]);
    if (root.parentElement) listeners.add(root.parentElement);
    const section = root.closest(".cc-section, .cc-drawer__section");
    if (section) listeners.add(section);
    const onKeyDown = (event: Event) => {
      const key = event as KeyboardEvent;
      if (key.key !== "/" || key.ctrlKey || key.metaKey || key.altKey || key.defaultPrevented || key.isComposing || key.keyCode === 229) return;
      const target = key.target as HTMLElement | null;
      if (!target?.closest || area(target) !== scope || target.isContentEditable
        || target.closest("input, textarea, select, [contenteditable], [role=textbox], [role=combobox], [role=dialog], [role=menu], [aria-modal=true]")) return;
      const input = root.querySelector<HTMLInputElement>(".cc-filterbar__search input");
      if (!input || input.matches(":disabled") || input.closest("[inert], [hidden], [aria-hidden=true]")
        || input.checkVisibility?.({ visibilityProperty: true }) === false) return;
      key.preventDefault();
      input.focus();
    };
    for (const listener of listeners) listener.addEventListener("keydown", onKeyDown);
    return () => {
      for (const listener of listeners) listener.removeEventListener("keydown", onKeyDown);
    };
  }, [hasSearch]);
  return (
    <div
      ref={rootRef}
      className={cx("cc-filterbar", className)}
      role="toolbar"
      aria-label={ariaLabel}
      data-testid={testId}
    >
      {search ? (
        <SearchField
          label={search.label}
          value={search.value}
          onChange={search.onChange}
          placeholder={search.placeholder ?? search.label}
          shortcut="/"
          aria-keyshortcuts="/"
          testId={search.testId}
          className="cc-filterbar__search"
          onKeyDown={event => {
            if (event.key !== "Escape" || !search.value || event.nativeEvent.isComposing || event.keyCode === 229) return;
            event.preventDefault();
            event.stopPropagation();
            search.onChange("");
          }}
        />
      ) : null}
      {afterSearch}
      {chips?.length ? (
        <span className="cc-strip cc-filterbar__strip">
          <span className="cc-filterbar__chips" {...chipStrip}>
            {chips.map(({ key, ...chip }, index) => (
              <FilterChip key={key ?? chip.testId ?? index} {...chip} />
            ))}
          </span>
          <StripSteps strip={chipStrip} kind="filters" />
        </span>
      ) : null}
      {children}
      {onClear && modified ? (
        <button
          type="button"
          className="cc-filterbar__clear"
          data-testid={clearTestId}
          onClick={() => {
            rootRef.current?.querySelector<HTMLInputElement>(".cc-filterbar__search input")?.focus({ preventScroll: true });
            onClear();
          }}
        >
          {clearLabel}
        </button>
      ) : null}
    </div>
  );
}
