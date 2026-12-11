import { describe, expect, it } from "vitest";

import { COMPOSER_MAX_ROWS, COMPOSER_MIN_ROWS, composerFits, composerRows } from "./composer-rows";

// The composer's height rule, as a function of what the browser measured:
// the height of the draft's laid-out text and the height of one line.

const LINE = 19.5; // 13px text at a line height of 1.5

const forLines = (lines: number, lineHeight = LINE) => composerRows(lines * lineHeight, lineHeight);

describe("the composer's rows", () => {
  it("are two for an empty draft and for a draft of one or two lines", () => {
    expect(composerRows(0, LINE)).toBe(2);
    expect(forLines(1)).toBe(2);
    expect(forLines(2)).toBe(2);
    expect(COMPOSER_MIN_ROWS).toBe(2);
  });

  it("are one more for each further line, up to ten", () => {
    for (let lines = 3; lines <= 10; lines += 1) {
      expect(forLines(lines), `${lines} lines`).toBe(lines);
    }
    expect(forLines(7)).toBe(7);
    expect(COMPOSER_MAX_ROWS).toBe(10);
  });

  it("stay at ten for a longer draft", () => {
    expect(forLines(11)).toBe(10);
    expect(forLines(12)).toBe(10);
    expect(forLines(400)).toBe(10);
  });

  it("follow the draft down again as lines are removed, back to two", () => {
    expect([11, 10, 9, 6, 3, 2, 1, 0].map((lines) => forLines(lines))).toEqual([10, 10, 9, 6, 3, 2, 2, 2]);
  });

  it("count whole lines when the measure is off by a fraction of a pixel", () => {
    // Seven lines of 19.5 px are 136.5 px; a browser may report 136 or 137.
    for (const reported of [136, 136.5, 137, 136.48, 136.52]) {
      expect(composerRows(reported, LINE), `${reported} px`).toBe(7);
    }
    // Nine lines stay nine a fraction above their height, and a fraction below.
    expect(composerRows(9 * LINE + 0.4, LINE)).toBe(9);
    expect(composerRows(9 * LINE - 0.4, LINE)).toBe(9);
    // Other line heights: 14px text (21 px a line) and 15px text (22.5 px).
    expect(forLines(7, 21)).toBe(7);
    expect(forLines(11, 22.5)).toBe(10);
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
      expect(composerRows(contentHeight, lineHeight), `${contentHeight} at ${lineHeight}`).toBe(2);
    }
  });
});

describe("whether the draft fits the composer", () => {
  const fitsAt = (lines: number, lineHeight = LINE) => composerFits(lines * lineHeight, lineHeight);

  it("does, up to ten lines", () => {
    for (let lines = 1; lines <= 10; lines += 1) {
      expect(fitsAt(lines), `${lines} lines`).toBe(true);
    }
  });

  it("does not, beyond ten lines", () => {
    for (const lines of [11, 12, 40, 400]) {
      expect(fitsAt(lines), `${lines} lines`).toBe(false);
    }
  });

  it("turns at the eleventh line whatever the line height, and counts whole lines", () => {
    for (const lineHeight of [19.5, 21, 22.5]) {
      expect(fitsAt(10, lineHeight), `ten lines of ${lineHeight} px`).toBe(true);
      expect(fitsAt(11, lineHeight), `eleven lines of ${lineHeight} px`).toBe(false);
      // A fraction of a pixel on either side of a whole number of lines.
      expect(composerFits(10 * lineHeight + 0.4, lineHeight)).toBe(true);
      expect(composerFits(11 * lineHeight - 0.4, lineHeight)).toBe(false);
    }
  });

  it("is not said of a measure that says nothing: the input then scrolls as a textarea does", () => {
    for (const [contentHeight, lineHeight] of [
      [0, LINE],
      [136.5, 0],
      [136.5, Number.NaN],
      [Number.NaN, LINE],
      [-5, LINE],
    ]) {
      expect(composerFits(contentHeight, lineHeight), `${contentHeight} at ${lineHeight}`).toBe(false);
    }
  });
});
