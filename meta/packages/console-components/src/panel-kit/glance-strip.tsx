import { useId, useState, type ReactNode } from "react";

import { cx } from "./cx";

/**
 * The glance strip under a panel header (spec A3.3): 2 to 5 figure cells in
 * one row, separated by 1 px rules like an instrument panel (no boxes), with
 * a rule below. Short dock panes offer the same figures on demand so the
 * list and its filters stay reachable, including in a horizontal split.
 */
export function GlanceStrip({
  ariaLabel,
  disclosureLabel = "summary",
  className,
  testId,
  children,
}: {
  /** "Topology at a glance". */
  ariaLabel?: string;
  /** What the button shows or hides in a short pane. */
  disclosureLabel?: string;
  className?: string;
  testId?: string;
  children?: ReactNode;
}) {
  const id = useId();
  const [expanded, setExpanded] = useState(false);
  return (
    <>
      <button
        type="button"
        className="cc-glance-toggle"
        aria-controls={id}
        aria-expanded={expanded}
        onClick={() => setExpanded(value => !value)}
      >
        {expanded ? "Hide " : "Show "}{disclosureLabel}
      </button>
      <div id={id} className={cx("cc-glance", className)} role={ariaLabel ? "group" : undefined} aria-label={ariaLabel} data-testid={testId}>
        {children}
      </div>
    </>
  );
}
