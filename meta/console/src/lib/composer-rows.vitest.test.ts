import { describe, expect, it } from "vitest";

import { COMPOSER_MAX_ROWS, COMPOSER_MIN_ROWS, composerRows } from "./composer-rows";

// The composer's height rule, as a function of what the browser measured:
// the height of the draft's laid-out text and the height of one line.

const LINE = 19.5; // 13px text at a line height of 1.5

const forLines = (lines: number, lineHeight = LINE) => composerRows(lines * lineHeight, lineHeight);

describe("the composer's rows", () => {
  it("are two for an empty draft and for a draft of one or two lines", () => {
    expect(composerRows(0, LINE)).toEqual({ rows: 2, scrolls: false });
    expect(forLines(1)).toEqual({ rows: 2, scrolls: false });
    expect(forLines(2)).toEqual({ rows: 2, scrolls: false });
    expect(COMPOSER_MIN_ROWS).toBe(2);
  });

  it("are one more for each further line, up to ten", () => {
    for (let lines = 3; lines <= 10; lines += 1) {
      expect(forLines(lines), `${lines} lines`).toEqual({ rows: lines, scrolls: false });
    }
    expect(forLines(7)).toEqual({ rows: 7, scrolls: false });
    expect(COMPOSER_MAX_ROWS).toBe(10);
  });

  it("stay at ten for a longer draft, which scrolls inside the input", () => {
    expect(forLines(11)).toEqual({ rows: 10, scrolls: true });
    expect(forLines(12)).toEqual({ rows: 10, scrolls: true });
    expect(forLines(400)).toEqual({ rows: 10, scrolls: true });
  });

  it("follow the draft down again as lines are removed, back to two", () => {
    const heights = [11, 10, 9, 6, 3, 2, 1, 0].map((lines) => forLines(lines));
    expect(heights.map((height) => height.rows)).toEqual([10, 10, 9, 6, 3, 2, 2, 2]);
    expect(heights.map((height) => height.scrolls)).toEqual([true, false, false, false, false, false, false, false]);
  });

  it("count whole lines when the measure is off by a fraction of a pixel", () => {
    // Seven lines of 19.5 px are 136.5 px; a browser may report 136 or 137.
    for (const reported of [136, 136.5, 137, 136.48, 136.52]) {
      expect(composerRows(reported, LINE), `${reported} px`).toEqual({ rows: 7, scrolls: false });
    }
    // Ten lines stay ten, and do not scroll, a fraction above their height.
    expect(composerRows(10 * LINE + 0.4, LINE)).toEqual({ rows: 10, scrolls: false });
    // Eleven lines scroll a fraction below theirs.
    expect(composerRows(11 * LINE - 0.4, LINE)).toEqual({ rows: 10, scrolls: true });
    // Other line heights: 14px text (21 px a line) and 15px text (22.5 px).
    expect(forLines(7, 21)).toEqual({ rows: 7, scrolls: false });
    expect(forLines(11, 22.5)).toEqual({ rows: 10, scrolls: true });
  });

  it("are two when the measure says nothing", () => {
    for (const [contentHeight, lineHeight] of [
      [136.5, 0],
      [136.5, -19.5],
      [136.5, Number.NaN],
      [Number.NaN, LINE],
      [Number.POSITIVE_INFINITY, LINE],
      [-5, LINE],
    ]) {
      expect(composerRows(contentHeight, lineHeight), `${contentHeight} at ${lineHeight}`).toEqual({ rows: 2, scrolls: false });
    }
  });
});
