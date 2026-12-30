import { describe, expect, it } from "vitest";
import { turnRailRange } from "./turn-rail-range";

describe("the turn rail while reading older messages", () => {
  it("keeps the measured newest window until there is an earlier visible turn", () => {
    expect(turnRailRange(100, 53, [])).toEqual({ start: 53, end: 100 });
    expect(turnRailRange(100, 53, [53, 54])).toEqual({ start: 53, end: 100 });
    expect(turnRailRange(100, 53, [0, 1])).toEqual({ start: 0, end: 47 });
    expect(turnRailRange(100, 53, [47, 48])).toEqual(turnRailRange(100, 53, [50]));
    expect(turnRailRange(5, 0, [0])).toEqual({ start: 0, end: 5 });
    expect(turnRailRange(30, 29, [9])).toEqual({ start: 29, end: 30 });
  });

  it("keeps a visible marker and an accessible path in each direction without growing the rail", () => {
    for (const capacity of [3, 4, 6, 12, 47, 48]) {
      for (const count of [capacity + 1, 190, 5000]) {
        const latest = count - capacity + 1;
        const range = (i: number) => turnRailRange(count, latest, [i]);
        for (let first = 0; first < count; first++) {
          const { start, end } = range(first);
          if (start > first || end <= first || start < 0 || end > count) throw Error(`Missing ${first} of ${count}`);
          if (end - start + Number(start > 0) + Number(end < count) > capacity) throw Error("Rail overflow");
          if (start > 0 && range(start - 1).start >= start) throw Error("Cannot go back");
          if (end < count && range(end).end <= end) throw Error("Cannot go forward");
        }
      }
    }
  });
});
