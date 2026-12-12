import { describe, expect, it } from "vitest";

import { createActivityLedger } from "../../lib/activity-ledger";
import type { ConsoleFrame } from "../../types";
import { feedHistoryToLedger, historyFramesOf, LiveActivityHistory } from "./history-frames";

const NOW = Date.parse("2026-11-01T12:00:00Z");
const RUN = "01900000-0000-7000-8000-00000000d0a1";
const TURN = "01900000-0000-7000-8000-00000000d0b1";

/** One agent's history page: a turn with a tool call. Each call builds new
 * objects, the way a page that loads again arrives. */
function page(identity: string | undefined = "billing"): ConsoleFrame[] {
  const at = (minutesAgo: number) => NOW - minutesAgo * 60_000;
  const base = { sourceKind: "console_event" as const, ...(identity ? { identity } : {}) };
  return [
    { ...base, id: "h-1", event: "user_input", timestampMs: at(30), interactionId: TURN, data: { content: "Refund order 77310.", origin_kind: "operator" } },
    { ...base, id: "h-2", event: "run_started", timestampMs: at(30), interactionId: TURN, runId: RUN, data: { run_id: RUN } },
    { ...base, id: "h-3", event: "tool_call_requested", timestampMs: at(29), interactionId: TURN, runId: RUN, data: { name: "refund", id: "call-1", args: { order: "77310" } } },
    { ...base, id: "h-4", event: "tool_execution_completed", timestampMs: at(29), interactionId: TURN, runId: RUN, data: { name: "refund", id: "call-1", result: "Refunded." } },
    { ...base, id: "h-5", event: "interaction_complete", timestampMs: at(28), interactionId: TURN, runId: RUN, data: { result: "Refunded 1,240 EUR." } },
  ] as ConsoleFrame[];
}

describe("live activity history", () => {
  it("keeps a large burst of worker events beyond the short Signals feed", () => {
    const live = new LiveActivityHistory();
    for (let index = 0; index < 520; index++) {
      live.add({ id: String(index), identity: `worker-${index}`, event: "member_ready", data: {} });
    }
    const before = live.history();
    const feed = live.recent();
    expect(before).toHaveLength(520);
    expect(before[519].identity).toBe("worker-0");
    expect(feed).toEqual(before.slice(0, 200));
    live.add({ ...before[1] });
    expect(live.history()).toBe(before);
    expect(live.recent()).toBe(feed);

    const correction = { ...before[1], identity: "corrected", frameVersion: 2 };
    live.add(correction);
    live.add({ ...before[1], frameVersion: 1 });
    expect(live.history()[1]).toBe(correction);
    expect(live.recent()[1]).toBe(correction);
    expect(feed[1].identity).toBe("worker-518");
    expect(before[1]).toBe(feed[1]);
  });

  it("bounds anonymous events and distinguishes events with the same id", () => {
    const live = new LiveActivityHistory(3);
    const first = { id: "1", event: "member_ready", data: {} };
    const other = { ...first, event: "member_retired" };
    const anonymous = { ...first, id: "" };
    live.add(first);
    live.add(other);
    live.add(anonymous);
    const full = live.history();
    expect(full).toEqual([anonymous, other, first]);
    live.add(anonymous);
    expect(live.history()).toEqual([anonymous, anonymous, other]);
    expect(full[2]).toBe(first);
  });
});

describe("history in the activity ledger", () => {
  it("lands once, however often its page loads", () => {
    const ledger = createActivityLedger({ now: () => NOW, notifyMs: 0 });
    expect(feedHistoryToLedger(ledger, "billing", page())).toBe(5);
    const totals = ledger.totals("billing");
    expect(totals.turnsStarted).toBe(1);
    expect(totals.turnsFinished).toBe(1);
    expect(totals.toolCalls).toBe(1);
    const events = ledger.series("billing", "events", { bins: 24, binMs: 3_600_000, endMs: NOW }).reduce((sum, n) => sum + n, 0);
    expect(events).toBe(totals.events);
    expect(ledger.runSpans("billing").map((run) => [run.runId, run.outcome])).toEqual([[RUN, "ok"]]);

    // The page again (a refresh, or the agent's chat opening): nothing goes in twice.
    expect(feedHistoryToLedger(ledger, "billing", page())).toBe(0);
    expect(ledger.totals("billing")).toEqual(totals);
    expect(ledger.runSpans("billing").length).toBe(1);

    // A newer version of a frame goes in; the ledger still counts its event once.
    const [, , , , done] = page();
    expect(feedHistoryToLedger(ledger, "billing", [{ ...done, frameVersion: 2 }])).toBe(1);
    expect(ledger.totals("billing")).toEqual(totals);
  });

  it("gives a frame without an identity the log's, and keeps each ledger's keys apart", () => {
    const ledger = createActivityLedger({ now: () => NOW, notifyMs: 0 });
    expect(feedHistoryToLedger(ledger, "billing", page(undefined))).toBe(5);
    expect(ledger.totals("billing").turnsStarted).toBe(1);
    // A new ledger (another console scope) takes the same history afresh.
    const other = createActivityLedger({ now: () => NOW, notifyMs: 0 });
    expect(feedHistoryToLedger(other, "billing", page())).toBe(5);
    expect(other.totals("billing").turnsStarted).toBe(1);
  });
});

describe("Activity history snapshots", () => {
  it("keeps the ordinary list stable for streamed fragments while retaining all internal events", () => {
    const source = { version: 1, events: page() };
    const logs = { billing: source };
    const original = historyFramesOf(logs, false);
    const complete = historyFramesOf(logs);
    source.events.push({ id: "token", data: {}, event: "text_delta" }, { id: "reasoning", data: {}, event: "reasoning_delta" });
    source.version += 2;
    expect(historyFramesOf(logs, false)).toBe(original);
    expect(historyFramesOf(logs)).toHaveLength(complete.length + 2);
    expect(complete).toHaveLength(original.length);
    source.events.push({ id: "turn", data: {}, event: "interaction_complete" });
    source.version++;
    const updated = historyFramesOf(logs, false);
    expect(updated).toHaveLength(original.length + 1);
    expect(updated.at(-1)?.event).toBe("interaction_complete");
    expect(historyFramesOf(logs, false)).toBe(updated);
  });

  it("touches only the changed agent when logs grow and preserves source order", () => {
    let reads = 0;
    const source = (agent: string) => ({
      version: 1,
      events: page(agent).map(frame => ({ ...frame, get event() { reads++; return frame.event; } })) as ConsoleFrame[],
    });
    const logs = { a: source("a"), b: source("b"), c: source("c") };
    const before = historyFramesOf(logs, false);
    const originalReads = reads;
    expect(before).toHaveLength(15);
    const next = { id: "another", identity: "b", event: "member_ready", data: {} };
    logs.b.events.push({ id: "delta", event: "text_delta", data: {} }, next);
    logs.b.version += 2;
    const after = historyFramesOf(logs, false);
    expect(reads).toBe(originalReads);
    expect(after).toEqual([...before.slice(0, 10), next, ...before.slice(10)]);
    expect(before).toHaveLength(15);
    const full = historyFramesOf(logs);
    expect(full).toHaveLength(17);
    logs.a.events.push({ id: "reasoning", event: "reasoning_delta", data: {} });
    logs.a.version++;
    expect(historyFramesOf(logs, false)).toBe(after);
    expect(historyFramesOf(logs)).toHaveLength(18);
    expect(full).toHaveLength(17);
    logs.b.events[0] = { ...next, id: "updated" };
    logs.b.version++;
    expect(historyFramesOf(logs, false)[5].id).toBe("updated");
  });

  it("rebuilds on corrections, trimming and replacement even at the same version and length", () => {
    const source = { version: 1, events: page() };
    const logs = { billing: source };
    const original = historyFramesOf(logs, false);
    source.events[0] = { ...source.events[0], id: "corrected" };
    source.events.push({ id: "stream", data: {}, event: "text_delta" });
    source.version += 2;
    expect(historyFramesOf(logs, false)[0].id).toBe("corrected");
    expect(original[0].id).not.toBe("corrected");
    source.events = source.events.slice(1);
    source.version++;
    expect(historyFramesOf(logs, false)).toHaveLength(original.length - 1);
    logs.billing = { version: source.version, events: page("next") };
    expect(historyFramesOf(logs, false)[0].identity).toBe("next");
  });
});
