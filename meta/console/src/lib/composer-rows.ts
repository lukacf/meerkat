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
 * The lines the input is tall for a draft whose laid-out text is
 * `contentHeight` px tall at `lineHeight` px a line, both as the browser
 * reports them (fractions of a pixel included). A measure that says nothing
 * (no layout, or a line height that is not a positive number) gives the two
 * lines of an empty draft.
 */
export function composerRows(contentHeight: number, lineHeight: number): number {
  if (!Number.isFinite(contentHeight) || !Number.isFinite(lineHeight) || lineHeight <= 0 || contentHeight <= 0) {
    return COMPOSER_MIN_ROWS;
  }
  // The text is a whole number of lines tall. Its measure can be off by a
  // fraction of a pixel on either side, so the nearest count is the count.
  const lines = Math.max(1, Math.round(contentHeight / lineHeight));
  return Math.min(COMPOSER_MAX_ROWS, Math.max(COMPOSER_MIN_ROWS, lines));
}
