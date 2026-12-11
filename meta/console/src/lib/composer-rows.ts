/**
 * How tall the chat composer's text input is, in lines.
 *
 * The input is two lines tall for an empty draft and for a draft of one or
 * two lines. It is one line taller for each further line of the draft, up to
 * ten; a longer draft scrolls inside the input, as a textarea does. A line is
 * a line as the input lays the draft out: a line break starts one, and so
 * does a wrap at the input's width.
 */
export const COMPOSER_MIN_ROWS = 2;
export const COMPOSER_MAX_ROWS = 10;

/**
 * The lines of a draft whose laid-out text is `contentHeight` px tall at
 * `lineHeight` px a line, both as the browser reports them (fractions of a
 * pixel included); `null` for a measure that says nothing (no layout, or a
 * line height that is not a positive number).
 */
function measuredLines(contentHeight: number, lineHeight: number): number | null {
  if (!Number.isFinite(contentHeight) || !Number.isFinite(lineHeight) || lineHeight <= 0 || contentHeight <= 0) {
    return null;
  }
  // The text is a whole number of lines tall. Its measure can be off by a
  // fraction of a pixel on either side, so the nearest count is the count.
  return Math.max(1, Math.round(contentHeight / lineHeight));
}

/**
 * The lines the input is tall for a measured draft. A measure that says
 * nothing gives the two lines of an empty draft.
 */
export function composerRows(contentHeight: number, lineHeight: number): number {
  const lines = measuredLines(contentHeight, lineHeight);
  if (lines === null) return COMPOSER_MIN_ROWS;
  return Math.min(COMPOSER_MAX_ROWS, Math.max(COMPOSER_MIN_ROWS, lines));
}

/**
 * Whether the whole of a measured draft is in view at the input's height: it
 * has ten lines or fewer. Such a draft has nothing to scroll and shows no
 * scrollbar. A measure that says nothing says nothing of this either: the
 * answer is `false`, and the input scrolls as a textarea does.
 */
export function composerFits(contentHeight: number, lineHeight: number): boolean {
  const lines = measuredLines(contentHeight, lineHeight);
  return lines !== null && lines <= COMPOSER_MAX_ROWS;
}
