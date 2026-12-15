import { describe, expect, it } from "vitest";
import type { ConsoleAgent, ConsoleFrame } from "../types";
import { trendFrames } from "./trend-frames";

const agent: ConsoleAgent = { agent_id: "a", member_id: "m", identity: "one", mob_id: "team", label: "One", kind: "member" };
const bounds = { fromMs: 10, splitMs: 20, untilMs: 30 };
function event(timestampMs: number, frame: Partial<ConsoleFrame> = {}): ConsoleFrame {
  return { id: String(timestampMs), event: "tool_execution_started", identity: "one", timestampMs, data: {}, ...frame };
}

describe("Today coordination inputs", () => {
  it("requires a single current visible member and an unambiguous log key", () => {
    for (const roster of [[], [agent, agent], [{ ...agent, unobserved: { reason: "refresh_pending", fields: ["state"] } }]]) {
      expect(trendFrames("one", bounds, roster, [event(10)], [], false)).toBeNull();
    }
    expect(trendFrames("one", bounds, [agent], [], [event(20)], true)).toBeNull();
    expect(trendFrames("one", bounds, [agent], [event(10, { runtimeKey: "a" })],
      [event(20, { runtimeKey: "b" })], false)).toBeNull();
  });

  it("excludes foreign observations and retains earlier starts without claiming coverage", () => {
    const before = event(9);
    const at = event(20, { mobId: "team" });
    expect(trendFrames("one", bounds, [agent], [event(30), event(10, { mobId: "other" }), at],
      [event(19, { identity: "someone" }), before], false)).toEqual({
      frames: [at, before], previousCoverage: "unavailable", currentCoverage: "partial",
    });
    expect(trendFrames("one", bounds, [agent], [], [event(10)], false)).toMatchObject({
      previousCoverage: "partial", currentCoverage: "unavailable",
    });
  });
});
