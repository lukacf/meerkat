import { act, render } from "@testing-library/react";
import React from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { ConsoleFrame } from "../types";
import {
  ActivityLedgerProvider,
  LEDGER_WINDOW_MS,
  createActivityLedger,
  createAgentResolver,
  useActivityLedger,
} from "./activity-ledger";

const NOW = Date.UTC(2026, 9, 31, 12, 0, 0);
const MIN = 60_000;
let serial = 0;

function frame(event: string, atMs: number, data: Record<string, unknown> = {}, extra: Partial<ConsoleFrame> = {}): ConsoleFrame {
  serial += 1;
  return { id: `l-${serial}`, event, identity: "domain:billing", timestampMs: atMs, data, ...extra };
}

const ledgerAt = (nowMs = NOW) => createActivityLedger({ now: () => nowMs, notifyMs: 0 });

afterEach(() => {
  vi.useRealTimers();
});

describe("reading a large colony", () => {
  it("evicts the least recently active agent, breaking ties by original insertion", () => {
    const ledger = ledgerAt();
    const add = (id: number, atMs = NOW - MIN) =>
      ledger.ingest(frame("run_started", atMs, {}, { identity: `agent-${id}`, runId: `run-${id}-${atMs}` }));
    for (let id = 0; id < 2_000; id++) add(id);
    expect(ledger.runSpans(null)).toHaveLength(2_000);
    add(2_000);
    expect(ledger.runSpans(null)[0]?.identity).toBe("agent-1");
    add(1, NOW);
    add(2, NOW);
    add(2, NOW - 2 * MIN);
    // Even an old backfill is admitted, then evicted by the next new agent.
    add(2_001, NOW - 3 * MIN);
    expect(ledger.identities()).toHaveLength(2_000);
    expect(ledger.identities().slice(0, 3)).toEqual(["agent-1", "agent-2", "agent-4"]);
    expect(ledger.identities().at(-1)).toBe("agent-2001");
    add(0, NOW);
    expect(ledger.identities().slice(0, 4)).toEqual(["agent-1", "agent-2", "agent-0", "agent-4"]);
    expect(ledger.runSpans("agent-2001")).toHaveLength(0);
    expect(ledger.runSpans("agent-0")).toHaveLength(1);
  });

  it("rebuilds eviction order after expiry and reset", () => {
    let now = NOW;
    const ledger = createActivityLedger({ now: () => now, notifyMs: 0 });
    const add = (id: number, atMs = now) =>
      ledger.ingest(frame("user_input", atMs, {}, { identity: `agent-${id}` }));
    for (let id = 0; id <= 2_000; id++) add(id, id < 10 ? NOW - LEDGER_WINDOW_MS : NOW);
    now += 2 * MIN;
    for (let i = 0; i < 500; i++) add(10);
    expect(ledger.identities()).toHaveLength(1_991);
    for (let id = 2_001; id <= 2_010; id++) add(id);
    expect(ledger.identities()).toHaveLength(2_000);
    expect(ledger.identities()[0]).toBe("agent-10");
    expect(ledger.totals("agent-11").events).toBe(0);
    ledger.reset();
    for (let id = 3_000; id <= 5_000; id++) add(id);
    expect(ledger.identities()).toHaveLength(2_000);
    expect(ledger.identities()[0]).toBe("agent-3001");
  });

  it("counts the latest 50,000 unique events once, in arrival order, across rollover and reset", () => {
    const ledger = ledgerAt();
    const first = frame("user_input", NOW);
    const second = frame("user_input", NOW);
    const third = frame("user_input", NOW);
    ledger.ingestMany([first, second, third]);
    for (let i = 3; i < 50_000; i++) ledger.ingest(frame("user_input", NOW - 1));
    expect(ledger.ingest(first)).toBe(false);
    expect(ledger.ingest(frame("user_input", NOW))).toBe(true);
    expect(ledger.ingest(second)).toBe(false);
    expect(ledger.ingest(first)).toBe(true);
    expect(ledger.ingest(third)).toBe(false);
    expect(ledger.ingest(second)).toBe(true);
    expect(ledger.totals(null).events).toBe(50_003);
    ledger.reset();
    expect(ledger.ingest(third)).toBe(true);
    expect(ledger.ingest(third)).toBe(false);
    expect(ledger.totals(null).events).toBe(1);
  });

  it("refreshes day charts across late events, aliases, hour changes and expiry without sharing mutable results", () => {
    let now = NOW;
    const ledger = createActivityLedger({ now: () => now, notifyMs: 0 });
    const first = NOW - LEDGER_WINDOW_MS;
    const previous = { bins: 24, binMs: 60 * MIN, endMs: NOW };
    const hourly = (who = "worker", endMs = NOW) => ledger.series(who, "events", { ...previous, endMs });
    const total = (who = "worker") => ledger.totals(who, { sinceMs: first, untilMs: NOW });
    for (let i = 0; i < 120; i++) {
      ledger.ingest(frame("user_input", first + i * MIN, {}, { identity: "worker" }));
    }
    const original = hourly();
    const counts = total();
    expect(original.slice(0, 3)).toEqual([60, 60, 0]);
    expect(counts.events).toBe(120);
    original[0] = 0;
    counts.events = 0;
    expect(hourly()[0]).toBe(60);
    expect(total().events).toBe(120);

    ledger.ingest(frame("user_input", first + 91 * MIN, {}, { identity: "worker" }));
    ledger.ingest(frame("run_started", first + MIN, {}, { identity: "worker", runId: "late" }));
    expect(hourly()[1]).toBe(61);
    expect(ledger.series("worker", "turnsStarted", previous)[0]).toBe(1);
    expect(total().events).toBe(121);
    expect(hourly("worker", NOW + 1).slice(0, 2)).toEqual([60, 60]);
    expect(hourly("worker", NOW + MIN * 60)[0]).toBe(61);

    ledger.ingest(frame("user_input", first + MIN, {}, { identity: "lead" }));
    ledger.setResolver(id => id === "worker" ? "lead" : id);
    expect(hourly("lead")[0]).toBe(61);
    expect(total("lead").events).toBe(122);
    now += MIN;
    const sweep = frame("user_input", now, {}, { identity: "other" });
    for (let i = 0; i < 500; i++) ledger.ingest(sweep);
    expect(hourly("lead")[0]).toBe(60);
    expect(total("lead").events).toBe(121);
    ledger.reset();
    expect(total("lead").events).toBe(0);
    expect(hourly("lead").every(value => value === 0)).toBe(true);
  });

  it("expires late arrivals and minute counts on their own boundaries between history sweeps", () => {
    let now = NOW;
    const ledger = createActivityLedger({ now: () => now, notifyMs: 0 });
    const first = NOW - LEDGER_WINDOW_MS;
    const sweep = () => {
      const current = frame("user_input", now, {}, { identity: "other" });
      for (let i = 0; i < 500; i++) ledger.ingest(current);
    };
    ledger.ingest(frame("run_started", NOW, {}, { runId: "current" }));
    sweep();
    ledger.ingest(frame("run_started", first, {}, { runId: "late" }));
    ledger.ingest(frame("tool_execution_started", first + 1, { id: "check" }));
    sweep();
    expect(ledger.runSpans(null).map(row => row.runId)).toEqual(["late", "current"]);
    now++;
    sweep();
    expect(ledger.runSpans(null).map(row => row.runId)).toEqual(["current"]);
    expect(ledger.toolSpans(null)).toHaveLength(1);
    now++;
    sweep();
    expect(ledger.toolSpans(null)).toHaveLength(0);
    expect(ledger.totals(null).turnsStarted).toBe(2);
    now = NOW + MIN;
    sweep();
    expect(ledger.totals(null).turnsStarted).toBe(1);
  });

  it("resolves each agent once for a span window and refreshes aliases without mutating previous reads", () => {
    const ledger = ledgerAt();
    for (let i = 0; i < 80; i++) {
      const identity = i % 2 ? "owner" : "worker";
      ledger.ingest(frame("run_started", NOW - i, {}, { identity, runId: "r" + i }));
      ledger.ingest(frame("tool_execution_started", NOW - i, { id: "t" + i }, { identity }));
    }
    const resolve = vi.fn((name: string) => name === "worker" ? "owner" : name);
    ledger.setResolver(resolve);
    const runs = ledger.runSpans(null);
    const tools = ledger.toolSpans(null);
    expect(runs.map((r) => r.identity)).toEqual(Array(80).fill("owner"));
    expect(tools.map((t) => t.identity)).toEqual(Array(80).fill("owner"));
    expect(resolve.mock.calls.length).toBeLessThanOrEqual(4);
    ledger.setResolver(null);
    expect(ledger.runSpans(null).at(-1)?.identity).toBe("worker");
    expect(ledger.toolSpans(null).at(-1)?.identity).toBe("worker");
    expect(runs.at(-1)?.identity).toBe("owner");
    expect(tools.at(-1)?.identity).toBe("owner");
    runs[0]!.runId = "changed";
    tools[0]!.startMs = 0;
    expect(ledger.runSpans(null)[0]?.runId).toBe("r79");
    expect(ledger.toolSpans(null)[0]?.startMs).toBe(NOW - 79);
  });

  it("keeps end-only, out-of-order and tied spans ordered across pruning and reset", () => {
    let now = NOW;
    const ledger = createActivityLedger({ now: () => now, notifyMs: 0 });
    const run = (id: string, time: number, identity: string, event = "run_started") =>
      ledger.ingest(frame(event, time, {}, { identity, runId: id }));
    const ids = () => ledger.runSpans(null).map((r) => r.runId);
    run("a", NOW - 12, "first");
    run("b", NOW - 4, "second", "interaction_complete");
    expect(ids()).toEqual(["a", "b"]);
    run("c", NOW - 4, "first");
    expect(ids()).toEqual(["a", "c", "b"]);
    run("b", NOW - 15, "second");
    expect(ids()).toEqual(["b", "a", "c"]);
    run("d", NOW, "second");
    expect(ids()).toEqual(["b", "a", "c", "d"]);
    expect(ledger.liveState("second").openRun?.runId).toBe("d");
    expect(ledger.liveState("first").openRun?.runId).toBe("c");
    run("c", NOW - 20, "first");
    expect(ledger.liveState("first").openRun?.runId).toBe("a");
    expect(ids()).toEqual(["c", "b", "a", "d"]);
    now += LEDGER_WINDOW_MS + 1;
    ledger.ingestMany(Array.from({ length: 500 }, () => frame("user_input", now, {}, { identity: "second" })));
    expect(ids()).toEqual([]);
    expect(ledger.liveState("second").openRun).toBeNull();
    run("e", now, "first");
    expect(ids()).toEqual(["e"]);
    ledger.reset();
    expect(ids()).toEqual([]);
  });

  it("reuses counted messages while unrelated turns advance and retires them with the history window", () => {
    let now = NOW;
    const ledger = createActivityLedger({ now: () => now, notifyMs: 0 });
    const resolve = vi.fn((name: string) => name);
    ledger.setResolver(resolve);
    ledger.ingest(frame("tool_call_requested", NOW - 10, { id: "c", name: "send_message", args: { to: "other" } }));
    expect(ledger.traffic()).toEqual([{ from: "domain:billing", to: "other", count: 1, lastMs: NOW - 10 }]);
    ledger.ingest(frame("run_started", NOW, {}, { runId: "another" }));
    resolve.mockClear();
    expect(ledger.totals(null).messagesSent).toBe(1);
    expect(ledger.traffic()[0]?.to).toBe("other");
    expect(resolve).not.toHaveBeenCalled();
    ledger.setResolver((name) => name === "other" ? "operator" : name);
    expect(ledger.traffic()[0]?.to).toBe("operator");
    now += LEDGER_WINDOW_MS;
    ledger.ingestMany(Array.from({ length: 500 }, () => frame("user_input", now)));
    expect(ledger.traffic()).toEqual([]);
  });

  it("indexes aliases once per roster and refreshes the index as identities change", () => {
    const ledger = ledgerAt();
    const agents = Array.from({ length: 520 }, (_, i) => `domain:billing-${i}`);
    ledger.ingestMany(agents.map((identity) => frame("run_started", NOW, {}, { identity, runId: identity })));
    let resolutions = 0;
    ledger.setResolver((key) => {
      resolutions++;
      return key;
    });
    for (const agent of agents) {
      expect(ledger.hasOpenRun(agent)).toBe(true);
      expect(ledger.totals(agent).turnsStarted).toBe(1);
    }
    expect(resolutions).toBeLessThan(agents.length * 5);

    ledger.setResolver((key) => key === agents[0] || key === "new-alias" ? agents[1] : key);
    expect(ledger.totals(agents[0]).turnsStarted).toBe(2);
    ledger.ingest(frame("run_started", NOW, {}, { identity: "new-alias", runId: "later" }));
    expect(ledger.totals(agents[1]).turnsStarted).toBe(3);
    ledger.reset();
    expect(ledger.hasOpenRun(agents[1])).toBe(false);
  });
});

describe("per agent per minute", () => {
  it("counts turns started and finished, failures, tool calls and events in minute bins", () => {
    const ledger = ledgerAt();
    ledger.ingestMany([
      frame("run_started", NOW - 10 * MIN, {}, { runId: "r1" }),
      frame("tool_call_requested", NOW - 10 * MIN + 1000, { id: "t1", name: "web_search" }),
      frame("interaction_complete", NOW - 9 * MIN, { result: "ok" }, { runId: "r1" }),
      frame("run_started", NOW - 3 * MIN, {}, { runId: "r2" }),
      frame("interaction_failed", NOW - 2 * MIN, { error_report: { class: "llm", message: "boom" } }, { runId: "r2" }),
      frame("text_delta", NOW - 2 * MIN, { delta: "x" }),
    ]);
    const window = { bins: 15, endMs: NOW };
    expect(ledger.series("domain:billing", "turnsStarted", window)).toEqual([0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
    expect(ledger.series("domain:billing", "turnsFinished", window)[6]).toBe(1);
    expect(ledger.series("domain:billing", "failures", window)[13]).toBe(1);
    expect(ledger.series("domain:billing", "toolCalls", window)[5]).toBe(1);
    // Plumbing (run starts, deltas) is no event; the tool call, the end and the failure are.
    expect(ledger.totals("domain:billing")).toEqual({ turnsStarted: 2, turnsFinished: 1, failures: 1, toolCalls: 1, messagesSent: 0, events: 3 });
    expect(ledger.series("domain:billing", "turnsStarted", { bins: 3, binMs: 5 * MIN, endMs: NOW })).toEqual([0, 1, 1]);
    expect(ledger.totals(null).turnsStarted).toBe(2);
  });

  it("keeps the edges of a short series and inclusive totals when scanning a full day out of order", () => {
    const ledger = ledgerAt();
    for (let i = 0; i < 180; i++) {
      const t = NOW - ((i * 13) % 180) * MIN;
      ledger.ingest(frame("tool_call_requested", t, { id: `m${i}`, name: "send_message", args: { to: "team/support" } }));
    }
    const short = { bins: 2, endMs: NOW };
    for (const who of [null, "domain:billing"]) {
      for (const metric of ["toolCalls", "messagesSent"] as const) {
        expect(ledger.series(who, metric, short)).toEqual([1, 1]);
        expect(ledger.series(who, metric, { ...short, endMs: NOW + 1 })).toEqual([1, 1]);
        expect(ledger.series(who, metric, { ...short, endMs: NOW + MIN + 1 })).toEqual([1, 0]);
        expect(ledger.series(who, metric, { ...short, binMs: 1.5 * MIN })).toEqual([2, 1]);
        expect(ledger.totals(who, { sinceMs: NOW - 2 * MIN + 1, untilMs: NOW })[metric]).toBe(3);
        expect(ledger.totals(who, { sinceMs: NOW + MIN, untilMs: NOW })[metric]).toBe(0);
        expect(ledger.totals(who, { untilMs: NOW - 2 * MIN })[metric]).toBe(178);
        expect(ledger.totals(who)[metric]).toBe(180);
      }
    }
  });

  it("counts one event once: a second delivery and a saved history copy", () => {
    const ledger = ledgerAt();
    const live = frame("tool_call_requested", NOW - MIN, { id: "t9", name: "web_search" }, { sourceKind: "console_event" });
    ledger.ingest(live);
    ledger.ingest({ ...live });
    ledger.ingest(frame("tool_call_requested", NOW - MIN + 5, { id: "t9", name: "web_search" }, { sourceKind: "session_history" }));
    ledger.ingest(frame("interaction_complete", NOW - MIN, {}, { runId: "r5" }));
    ledger.ingest(frame("run_completed", NOW - MIN, {}, { runId: "r5" }));
    ledger.ingest(frame("user_input", NOW - 2 * MIN, { content: "Go" }, { sourceKind: "send", interactionId: "i-5" }));
    ledger.ingest(frame("user_input", NOW - 2 * MIN + 80, { content: "Go" }, { sourceKind: "session_history", interactionId: "i-5" }));
    expect(ledger.totals("domain:billing").toolCalls).toBe(1);
    expect(ledger.totals("domain:billing").turnsFinished).toBe(1);
    // The tool call, the turn's end and the input: three events.
    expect(ledger.totals("domain:billing").events).toBe(3);
  });

  it("keeps a day: older frames are not counted", () => {
    const ledger = ledgerAt();
    expect(ledger.ingest(frame("interaction_complete", NOW - LEDGER_WINDOW_MS - MIN, {}, { runId: "old" }))).toBe(false);
    expect(ledger.totals(null).turnsFinished).toBe(0);
  });
});

describe("run spans", () => {
  it("rolls a busy agent forward at the run and tool limits without losing its live edge", () => {
    const ledger = ledgerAt();
    const identity = "domain:billing";
    const start = NOW - 10 * MIN;
    for (let i = 0; i < 540; i++) {
      const t = start + i * 1_000;
      const runId = "r" + i;
      ledger.ingest(frame("run_started", t, {}, { runId, interactionId: "i" + i }));
      for (let j = 0; j < 2; j++) {
        const tool = { id: "t" + (2 * i + j), name: "check" };
        ledger.ingest(frame("tool_call_requested", t + 10 + j * 100, tool));
        ledger.ingest(frame("tool_execution_started", t + 20 + j * 100, tool));
        ledger.ingest(frame("tool_execution_completed", t + 90 + j * 100, tool));
      }
      ledger.ingest(frame("interaction_complete", t + 900, {}, { interactionId: "i" + i }));
    }
    const runs = ledger.runSpans(identity);
    const tools = ledger.toolSpans(identity);
    expect(runs).toHaveLength(500);
    expect(tools).toHaveLength(1_000);
    expect([runs[0]?.runId, runs.at(-1)?.runId]).toEqual(["r40", "r539"]);
    expect(runs.at(-1)).toMatchObject({ outcome: "ok", toolCalls: 2 });
    expect(tools[0]?.key).toBe("tool:domain:billing:t80");
    expect(tools.at(-1)?.key).toBe("tool:domain:billing:t1079");
    expect(ledger.totals(identity)).toMatchObject({ turnsStarted: 540, turnsFinished: 540, toolCalls: 1_080 });
    ledger.ingest(frame("run_started", NOW - 40, {}, { runId: "live" }));
    ledger.ingest(frame("tool_execution_started", NOW - 30, { id: "live", name: "check" }));
    ledger.ingest(frame("interaction_complete", NOW - 100 * MIN, {}, { runId: "old" }));
    ledger.ingest(frame("tool_execution_completed", NOW - 100 * MIN, { id: "old", name: "check" }));
    expect(ledger.liveState(identity)).toMatchObject({ openRun: { runId: "live" }, openTool: { key: "tool:domain:billing:live" } });
    expect(ledger.runSpans(identity)[0]?.runId).toBe("r41");
    expect(ledger.toolSpans(identity)[0]?.key).toBe("tool:domain:billing:t81");
  });

  it("evicts the oldest open run only when no closed span can leave", () => {
    const ledger = ledgerAt();
    ledger.ingestMany(Array.from({ length: 510 }, (_, i) =>
      frame("run_started", NOW - 10_000 + i, {}, { runId: String(i) })));
    expect(ledger.runSpans(null)[0]?.runId).toBe("10");
    ledger.ingest(frame("interaction_complete", NOW - 500, {}, { runId: "509" }));
    ledger.ingest(frame("run_started", NOW - 100, {}, { runId: "current" }));
    expect(ledger.runSpans(null)[0]?.runId).toBe("10");
    expect(ledger.runSpans(null).some(run => run.runId === "509")).toBe(false);
    expect(ledger.liveState("domain:billing").openRun?.runId).toBe("current");
  });

  it("ends stale tools on a lifecycle change even if history arrives out of order", () => {
    for (const late of [false, true]) {
      const ledger = ledgerAt();
      const tool = frame("tool_execution_started", NOW - 4 * MIN, { id: "before", name: "check" });
      const reset = frame("identity_reset", NOW - 3 * MIN);
      const live = frame("tool_execution_started", NOW - 2 * MIN, { id: "after", name: "check" });
      ledger.ingestMany(late ? [live, reset, tool] : [tool, reset, live]);
      expect(ledger.toolSpans(null)[0]).toMatchObject({ endMs: NOW - 3 * MIN, outcome: "cancelled" });
      expect(ledger.liveState("domain:billing").openTool?.key).toBe("tool:domain:billing:after");
      ledger.ingest(frame("identity_respawned", NOW - MIN));
      expect(ledger.liveState("domain:billing").openTool).toBeNull();
    }
  });

  it("pairs a run's start and end by run id, or by interaction when the end names only that", () => {
    const ledger = ledgerAt();
    ledger.ingest(frame("run_started", NOW - 5 * MIN, {}, { runId: "r1", interactionId: "i1" }));
    expect(ledger.hasOpenRun("domain:billing")).toBe(true);
    expect(ledger.liveState("domain:billing").openRun).toMatchObject({ runId: "r1", startMs: NOW - 5 * MIN });
    ledger.ingest(frame("interaction_failed", NOW - 4 * MIN, { reason: "lifecycle_mutation" }, { interactionId: "i1" }));
    expect(ledger.hasOpenRun("domain:billing")).toBe(false);
    expect(ledger.runSpans("domain:billing")).toEqual([
      expect.objectContaining({ runId: "r1", interactionId: "i1", startMs: NOW - 5 * MIN, endMs: NOW - 4 * MIN, outcome: "cancelled" }),
    ]);
  });

  it("merges an end that arrives before its start, and ends open runs on a lifecycle change", () => {
    const ledger = ledgerAt();
    ledger.ingest(frame("interaction_complete", NOW - 2 * MIN, {}, { runId: "r2" }));
    ledger.ingest(frame("run_started", NOW - 3 * MIN, {}, { runId: "r2" }));
    ledger.ingest(frame("run_started", NOW - MIN, {}, { runId: "r3" }));
    ledger.ingest(frame("tool_call_requested", NOW - MIN + 10, { id: "t1", name: "web_search" }));
    expect(ledger.liveState("domain:billing").openRun?.toolCalls).toBe(1);
    ledger.ingest(frame("identity_respawned", NOW - 30_000, { generation: 2 }));
    const spans = ledger.runSpans("domain:billing", { sinceMs: NOW - 10 * MIN, untilMs: NOW });
    expect(spans.map((span) => [span.runId, span.startMs, span.endMs, span.outcome])).toEqual([
      ["r2", NOW - 3 * MIN, NOW - 2 * MIN, "ok"],
      ["r3", NOW - MIN, NOW - 30_000, "cancelled"],
    ]);
    expect(ledger.hasOpenRun("domain:billing")).toBe(false);
  });

  it("ends only what started before a lifecycle change, whichever arrives first", () => {
    // A live run, then an old respawn from history: the run stays open.
    const ledger = ledgerAt();
    ledger.ingest(frame("run_started", NOW - MIN, { run_id: "run-live" }, { runId: "run-live", interactionId: "turn-live", sourceKind: "console_event" }));
    ledger.ingest(frame("turn_started", NOW - MIN + 100, { turn_number: 1 }, { runId: "run-live" }));
    ledger.ingestMany([frame("identity_respawned", NOW - 120 * MIN, {}, { sourceKind: "session_history" })]);
    ledger.ingestMany([frame("identity_respawned", NOW - 120 * MIN, {}, { sourceKind: "session_history" })]);
    const [run] = ledger.runSpans("domain:billing");
    expect([run?.endMs, run?.outcome]).toEqual([undefined, undefined]);
    expect(ledger.hasOpenRun("domain:billing")).toBe(true);
    expect(ledger.liveState("domain:billing").callingModel).toBe(true);
    // A run from history that started before a respawn the ledger already
    // saw, with no end of its own: the respawn ended it.
    const later = ledgerAt();
    later.ingest(frame("identity_respawned", NOW - 30 * MIN));
    later.ingestMany([
      frame("run_started", NOW - 40 * MIN, {}, { runId: "run-old" }),
      frame("turn_started", NOW - 40 * MIN + 100, { turn_number: 1 }, { runId: "run-old" }),
    ]);
    expect(later.runSpans("domain:billing").map((span) => [span.runId, span.endMs, span.outcome])).toEqual([["run-old", NOW - 30 * MIN, "cancelled"]]);
    expect(later.liveState("domain:billing")).toMatchObject({ openRun: null, callingModel: false });
    // One that started after it stays open.
    later.ingest(frame("run_started", NOW - 10 * MIN, {}, { runId: "run-new" }));
    expect(later.liveState("domain:billing").openRun?.runId).toBe("run-new");
  });

  it("keeps a late history page from opening or ending the newest model call", () => {
    const ledger = ledgerAt();
    const live = () => ledger.liveState("domain:billing").callingModel;
    const run = { runId: "run", interactionId: "interaction" };
    ledger.ingest(frame("run_started", NOW - 6 * MIN, {}, run));
    ledger.ingest(frame("turn_completed", NOW - 4 * MIN, {}, run));
    ledger.ingest(frame("turn_started", NOW - 5 * MIN, {}, run));
    expect(live()).toBe(false);
    ledger.ingest(frame("turn_started", NOW - 2 * MIN, {}, run));
    ledger.ingest(frame("turn_started", NOW - 5 * MIN, {}, run));
    ledger.ingest(frame("turn_completed", NOW - 3 * MIN, {}, run));
    expect(live()).toBe(true);
    ledger.ingest(frame("interaction_complete", NOW - MIN, {}, { interactionId: "interaction" }));
    expect(live()).toBe(false);
    ledger.ingest(frame("turn_started", NOW - 2 * MIN, {}, run));
    expect(live()).toBe(false);
  });

  it("keeps tool executions with their duration, and model calls while open", () => {
    const ledger = ledgerAt();
    ledger.ingest(frame("tool_execution_completed", NOW - MIN, { id: "t1", name: "web_search", is_error: false, duration_ms: 4200 }));
    ledger.ingest(frame("tool_execution_started", NOW - 20_000, { id: "t2", name: "payment_api" }));
    ledger.ingest(frame("turn_started", NOW - 10_000, { turn_number: 1 }, { runId: "r9" }));
    expect(ledger.toolSpans("domain:billing")[0]).toMatchObject({ startMs: NOW - MIN - 4200, endMs: NOW - MIN, durationMs: 4200, outcome: "ok" });
    const live = ledger.liveState("domain:billing");
    expect(live.openTool).toMatchObject({ key: "tool:domain:billing:t2", startMs: NOW - 20_000 });
    expect(live.callingModel).toBe(true);
    expect(live.lastActivityMs).toBe(NOW - 10_000);
    ledger.ingest(frame("tool_execution_timed_out", NOW - 5_000, { id: "t2", name: "payment_api", timeout_ms: 15_000 }));
    ledger.ingest(frame("turn_completed", NOW - 4_000, { stop_reason: "end_turn" }, { runId: "r9" }));
    expect(ledger.liveState("domain:billing")).toMatchObject({ openTool: null, callingModel: false });
  });
});

describe("peer traffic per ordered pair", () => {
  const agents = [
    { identity: "domain:billing", member_id: "billing-member", agent_id: "billing-member", label: "Billing" },
    { identity: "domain:support", member_id: "support-member", agent_id: "support-member", label: "Support" },
    { identity: "router:main", member_id: "router-member", agent_id: "router-member", label: "Router" },
  ];

  /** A send tool's receipt: the envelope id the recipient's notice carries as its delivery id. */
  const receipt = (callId: string, name: string, envelope: string, atMs: number, identity = "domain:billing") => frame("tool_result_received", atMs, {
    id: callId, name, is_error: false,
    content: [{ type: "text", text: JSON.stringify({ kind: "peer_message", receipt: { envelope_id: envelope, kind: "peer_message_sent" } }) }],
  }, { identity });
  const notice = (identity: string, atMs: number, block: Record<string, unknown>, extra: Partial<ConsoleFrame> = {}) =>
    frame("system_notice", atMs, { blocks: [{ type: "comms", direction: "incoming", ...block }] }, { identity, ...extra });

  it("counts a message once however many of its ends are seen", () => {
    const ledger = ledgerAt();
    ledger.setResolver(createAgentResolver(agents));
    // Billing asks a peer by its opaque id; the receipt names the envelope.
    ledger.ingest(frame("tool_call_requested", NOW - 5 * MIN, { id: "m1", name: "send_request", args: { peer_id: "peer-7", body: "Refund?" } }));
    ledger.ingest(receipt("m1", "send_request", "env-1", NOW - 5 * MIN + 100));
    // Support's notice of it, live and as the session's saved copy.
    const request = { kind: "request", peer: { id: "peer-1", display_name: "reference-mob/lead/billing-member" }, delivery_id: "env-1" };
    ledger.ingest(notice("domain:support", NOW - 5 * MIN + 800, request, { sourceKind: "console_event" }));
    ledger.ingest(notice("domain:support", NOW - 5 * MIN + 900, request, { sourceKind: "session_history" }));
    // Support replies; Billing's notice of the reply arrives before Support's receipt.
    ledger.ingest(frame("tool_call_requested", NOW - 4 * MIN, { id: "m2", name: "send_response", args: { peer_id: "peer-1" } }, { identity: "domain:support" }));
    ledger.ingest(notice("domain:billing", NOW - 4 * MIN + 500, { kind: "response_terminal", peer: { id: "peer-7", display_name: "reference-mob/lead/support-member" }, delivery_id: "env-2" }));
    ledger.ingest(receipt("m2", "send_response", "env-2", NOW - 4 * MIN + 600, "domain:support"));
    // Two more messages: one seen by its sender only, one from an agent outside the console.
    ledger.ingest(frame("tool_call_requested", NOW - 2 * MIN, { id: "m3", name: "send_message", args: { to: "Support" } }));
    ledger.ingest(notice("domain:billing", NOW - 90_000, { kind: "message", peer: { id: "peer-x", display_name: "partner-mob/lead/carrier" }, delivery_id: "env-9" }));
    // A kickoff notice is no message.
    ledger.ingest(notice("domain:billing", NOW - MIN, { kind: "lifecycle", intent: "mob.kickoff_started", peer: { id: "peer-9", display_name: "router-member" } }));
    expect(ledger.traffic({ sinceMs: NOW - 60 * MIN })).toEqual([
      { from: "domain:billing", to: "domain:support", count: 2, lastMs: NOW - 2 * MIN },
      { from: "carrier", to: "domain:billing", count: 1, lastMs: NOW - 90_000 },
      { from: "domain:support", to: "domain:billing", count: 1, lastMs: NOW - 4 * MIN },
    ]);
    expect(ledger.totals("domain:billing").messagesSent).toBe(2);
    expect(ledger.totals("domain:support").messagesSent).toBe(1);
    // Busiest first, then the most recent.
    expect(ledger.traffic({ sinceMs: NOW - 3 * MIN })).toEqual([
      { from: "carrier", to: "domain:billing", count: 1, lastMs: NOW - 90_000 },
      { from: "domain:billing", to: "domain:support", count: 1, lastMs: NOW - 2 * MIN },
    ]);
    expect(ledger.series("domain:billing", "messagesSent", { bins: 6, endMs: NOW })).toEqual([0, 1, 0, 0, 1, 0]);
  });

  it("learns an opaque peer id from the notice its message became", () => {
    const ledger = ledgerAt();
    ledger.setResolver(createAgentResolver(agents));
    // No peers list and no name: only the message ties peer-5 to Router.
    ledger.ingest(frame("tool_call_requested", NOW - 3 * MIN, { id: "m1", name: "send_message", args: { peer_id: "peer-5" } }));
    ledger.ingest(receipt("m1", "send_message", "env-5", NOW - 3 * MIN + 50));
    ledger.ingest(notice("router:main", NOW - 3 * MIN + 400, { kind: "message", peer: { id: "peer-1", display_name: "billing-member" }, delivery_id: "env-5" }));
    // A later message to the same peer id, seen from its sender only.
    ledger.ingest(frame("tool_call_requested", NOW - MIN, { id: "m2", name: "send_message", args: { peer_id: "peer-5" } }));
    expect(ledger.traffic()).toEqual([{ from: "domain:billing", to: "router:main", count: 2, lastMs: NOW - MIN }]);
  });

  it("merges a pair recorded under a name once the agents resolve it", () => {
    const ledger = ledgerAt();
    ledger.ingest(frame("tool_call_requested", NOW - MIN, { id: "m1", name: "send_message", args: { to: "team/router-member" } }));
    expect(ledger.traffic()[0]).toMatchObject({ from: "domain:billing", to: "router-member" });
    ledger.setResolver(createAgentResolver(agents));
    ledger.ingest(frame("tool_call_requested", NOW - 30_000, { id: "m2", name: "send_message", args: { to: "Router" } }));
    expect(ledger.traffic()).toEqual([{ from: "domain:billing", to: "router:main", count: 2, lastMs: NOW - 30_000 }]);
  });
});

describe("one message, many frames", () => {
  const agents = [
    { identity: "domain:billing", member_id: "billing-member", agent_id: "billing-member", label: "Billing" },
    { identity: "domain:support", member_id: "support-member", agent_id: "support-member", label: "Support" },
  ];
  const billing = { id: "peer-1", display_name: "reference-mob/lead/billing-member" };
  const support = { id: "peer-7", display_name: "reference-mob/lead/support-member" };
  /** Billing's peers list: how its send calls' peer ids resolve. */
  const peersList = () => frame("tool_result_received", NOW - 30 * MIN, {
    id: "p0", name: "peers",
    content: [{ type: "text", text: JSON.stringify({ peers: [{ peer_id: support.id, name: support.display_name }] }) }],
  });
  const send = (n: number, to = support) => ({
    id: `demo-call-${n}`, name: "send_message", args: { body: `Status ${n}?`, handling_mode: "queue", peer_id: to.id },
  });
  /** One message as the console sees it, no receipt: the sender's call and its
   * saved copy (one call id), the recipient's comms notice and its ingest (one
   * delivery id). */
  const fourFrames = (n: number, atMs: number, lagMs = 300, from = "domain:billing", to = "domain:support", sender = billing, recipient = support): ConsoleFrame[] => [
    frame("tool_call_requested", atMs, send(n, recipient), { identity: from, sourceKind: "console_event" }),
    frame("tool_call_requested", atMs, send(n, recipient), { identity: from, sourceKind: "session_history" }),
    frame("system_notice", atMs + lagMs, { blocks: [{ type: "comms", direction: "incoming", kind: "message", peer: sender, delivery_id: `env-${n}` }] }, { identity: to, sourceKind: "session_history" }),
    frame("peer_content_ingested", atMs + lagMs, { delivery_id: `env-${n}`, kind: "message", peer: sender }, { identity: to, sourceKind: "console_event" }),
  ];
  /** The send's receipt, live and as the saved copy (which names no tool). */
  const receipts = (n: number, atMs: number, from = "domain:billing"): ConsoleFrame[] => {
    const content = [{ type: "text", text: JSON.stringify({ kind: "peer_message", receipt: { envelope_id: `env-${n}`, kind: "peer_message_sent" } }) }];
    return [
      frame("tool_execution_completed", atMs, { id: `demo-call-${n}`, name: "send_message", is_error: false, content }, { identity: from }),
      frame("tool_result_received", atMs, { id: `demo-call-${n}`, name: null, content }, { identity: from, sourceKind: "session_history" }),
    ];
  };
  const total = (ledger: ReturnType<typeof ledgerAt>) => ledger.traffic({ sinceMs: NOW - 60 * MIN }).reduce((n, row) => n + row.count, 0);

  it("counts the four frames of one message once, in any order", () => {
    const frames = fourFrames(1, NOW - 5 * MIN);
    for (const order of [frames, [...frames].reverse(), [frames[2]!, frames[0]!, frames[3]!, frames[1]!]]) {
      const ledger = ledgerAt();
      ledger.setResolver(createAgentResolver(agents));
      ledger.ingest(peersList());
      for (const item of order) ledger.ingest(item);
      expect(ledger.traffic({ sinceMs: NOW - 60 * MIN })).toEqual([
        { from: "domain:billing", to: "domain:support", count: 1, lastMs: NOW - 5 * MIN },
      ]);
      expect(ledger.totals("domain:billing").messagesSent).toBe(1);
    }
  });

  it("counts each of 13 messages a pair sends within a minute once", () => {
    // Without receipts the ends pair one to one; with receipts (one of them
    // only as its saved copy) every end joins by id, whatever order they land in.
    for (const [withReceipts, reversed] of [[false, false], [true, false], [true, true]]) {
      const ledger = ledgerAt();
      ledger.setResolver(createAgentResolver(agents));
      ledger.ingest(peersList());
      const frames: ConsoleFrame[] = [];
      for (let n = 0; n < 13; n += 1) {
        const atMs = NOW - 3 * MIN + n * 4_000;
        // Deliveries land late and out of step with the calls.
        frames.push(...fourFrames(n, atMs, 9_000 - (n % 3) * 4_000));
        if (withReceipts) frames.push(...receipts(n, atMs + 50).slice(n === 6 ? 1 : 0));
      }
      // Support answers twice in the same minute.
      frames.push(...fourFrames(20, NOW - 2 * MIN, 300, "domain:support", "domain:billing", support, billing));
      frames.push(...fourFrames(21, NOW - 2 * MIN + 1_000, 300, "domain:support", "domain:billing", support, billing));
      const peersOfSupport = frame("tool_result_received", NOW - 30 * MIN, {
        id: "p1", name: "peers",
        content: [{ type: "text", text: JSON.stringify({ peers: [{ peer_id: billing.id, name: billing.display_name }] }) }],
      }, { identity: "domain:support" });
      ledger.ingest(peersOfSupport);
      frames.sort((a, b) => (a.timestampMs ?? 0) - (b.timestampMs ?? 0));
      ledger.ingestMany(reversed ? frames.reverse() : frames);
      expect(ledger.traffic({ sinceMs: NOW - 60 * MIN }).map(({ from, to, count }) => ({ from, to, count }))).toEqual([
        { from: "domain:billing", to: "domain:support", count: 13 },
        { from: "domain:support", to: "domain:billing", count: 2 },
      ]);
      expect(total(ledger)).toBe(15);
      expect(ledger.totals("domain:billing").messagesSent).toBe(13);
    }
  });

  it("counts a refused send as no message, from its live result or its saved copy, in any order", () => {
    for (const source of ["console_event", "session_history"]) {
      for (const resultFirst of [false, true]) {
        const ledger = ledgerAt();
        ledger.setResolver(createAgentResolver(agents));
        ledger.ingest(peersList());
        const call = send(9);
        const refusal = JSON.stringify({ error: "access_denied", message: "Tool 'send_message' is not allowed by policy" });
        const result = frame("tool_result_received", NOW - MIN + 100, {
          id: call.id, name: source === "session_history" ? null : "send_message",
          content: [{ type: "text", text: refusal }],
        }, { sourceKind: source });
        if (resultFirst) ledger.ingest(result);
        ledger.ingest(frame("tool_call_requested", NOW - MIN, call, { sourceKind: "console_event" }));
        if (!resultFirst) ledger.ingest(result);
        ledger.ingest(frame("tool_call_requested", NOW - MIN, call, { sourceKind: "session_history" }));
        expect(ledger.traffic()).toEqual([]);
        expect(ledger.totals("domain:billing").messagesSent).toBe(0);
      }
    }
  });

  it("keeps ends more than a minute apart, or tied to other ids, as two messages", () => {
    const ledger = ledgerAt();
    ledger.setResolver(createAgentResolver(agents));
    ledger.ingest(peersList());
    const [call, copy] = fourFrames(1, NOW - 10 * MIN);
    const [, , notice, ingest] = fourFrames(2, NOW - 5 * MIN);
    for (const item of [call!, copy!, notice!, ingest!]) ledger.ingest(item);
    expect(total(ledger)).toBe(2);
    // A receipted call waits for its own delivery: it does not take another one close by.
    const [call3] = fourFrames(3, NOW - 2 * MIN);
    const [, , , ingest4] = fourFrames(4, NOW - 2 * MIN + 2_000);
    for (const item of [call3!, ...receipts(3, NOW - 2 * MIN + 50), ingest4!]) ledger.ingest(item);
    expect(total(ledger)).toBe(4);
  });
});

describe("bounds", () => {
  it("keeps at most 2000 agents, dropping the least recently active", () => {
    const ledger = ledgerAt();
    const frames: ConsoleFrame[] = [];
    for (let i = 0; i < 2001; i++) {
      frames.push(frame("interaction_complete", NOW - 3 * 60 * MIN + i * 1000, {}, { identity: `agent:${i}`, runId: `r${i}` }));
    }
    ledger.ingestMany(frames);
    const identities = ledger.identities();
    expect(identities).toHaveLength(2000);
    expect(identities).not.toContain("agent:0");
    expect(identities[0]).toBe("agent:2000");
  });
});

describe("change notices", () => {
  it("keeps the initial resolver window for a short run without publishing an empty state", () => {
    vi.useFakeTimers();
    const ledger = createActivityLedger({ now: () => NOW, notifyMs: 250 });
    const states: boolean[] = [];
    ledger.subscribe(() => states.push(ledger.hasOpenRun("lead")));
    const before = ledger.getVersion();
    const peers = ledger.getPeersVersion();
    ledger.setResolver(name => name);
    vi.advanceTimersByTime(120);
    ledger.setResolver(name => name === "worker" ? "lead" : name);
    expect(ledger.getPeersVersion()).toBe(peers);
    const run = { identity: "worker", runId: "short" };
    ledger.ingest(frame("run_started", NOW, {}, run));
    vi.advanceTimersByTime(129);
    expect(states).toEqual([]);
    expect(ledger.getVersion()).toBe(before);
    vi.advanceTimersByTime(1);
    expect(states).toEqual([true]);
    ledger.ingest(frame("run_completed", NOW, {}, run));
    vi.advanceTimersByTime(250);
    expect(states).toEqual([true, false]);
  });

  it("installs a resolver without waking empty readers and publishes the first activity", () => {
    vi.useFakeTimers();
    const ledger = createActivityLedger({ now: () => NOW, notifyMs: 250 });
    const heard = vi.fn();
    ledger.subscribe(heard);
    ledger.setResolver(name => name === "worker" ? "lead" : name);
    vi.advanceTimersByTime(250);
    expect(heard).not.toHaveBeenCalled();
    ledger.ingest(frame("user_input", NOW, {}, { identity: "worker" }));
    vi.advanceTimersByTime(250);
    expect(heard).toHaveBeenCalledTimes(1);
    expect(ledger.identities()).toEqual(["lead"]);
    ledger.setResolver(name => name === "lead" ? "owner" : name);
    vi.advanceTimersByTime(250);
    expect(heard).toHaveBeenCalledTimes(2);
    expect(ledger.identities()).toEqual(["owner"]);
  });

  it("still publishes resolver changes for peer names learned outside the activity window", () => {
    const ledger = ledgerAt();
    ledger.ingest(frame("peer_content_ingested", NOW - LEDGER_WINDOW_MS - 1, {
      peer: { id: "peer-1", display_name: "worker" },
    }));
    expect(ledger.identities()).toEqual([]);
    const heard = vi.fn();
    ledger.subscribe(heard);
    const before = ledger.getPeersVersion();
    ledger.setResolver(name => name === "worker" ? "lead" : undefined);
    expect(ledger.getPeersVersion()).toBeGreaterThan(before);
    expect(heard).toHaveBeenCalledTimes(1);
    expect(ledger.peerIds().get("lead")).toEqual(["peer-1"]);
  });

  it("publishes a burst of changes once per interval", () => {
    vi.useFakeTimers();
    const ledger = createActivityLedger({ now: () => NOW, notifyMs: 250 });
    const heard = vi.fn();
    ledger.subscribe(heard);
    const before = ledger.getVersion();
    ledger.ingest(frame("interaction_complete", NOW - MIN, {}, { runId: "a" }));
    ledger.ingest(frame("interaction_complete", NOW - MIN, {}, { runId: "b" }));
    expect(heard).not.toHaveBeenCalled();
    expect(ledger.getVersion()).toBe(before);
    vi.advanceTimersByTime(250);
    expect(heard).toHaveBeenCalledTimes(1);
    expect(ledger.getVersion()).toBeGreaterThan(before);
    // Nothing changed: nothing to publish.
    ledger.ingest(frame("interaction_complete", NOW - MIN, {}, { runId: "a" }));
    vi.advanceTimersByTime(250);
    expect(heard).toHaveBeenCalledTimes(1);
  });

  it("re-renders a panel that reads it, and reads an empty ledger without a provider", () => {
    const ledger = ledgerAt();
    function Turns({ identity }: { identity: string }) {
      const view = useActivityLedger();
      return React.createElement("span", { "data-testid": "turns" }, String(view.totals(identity).turnsFinished));
    }
    const lone = render(React.createElement(Turns, { identity: "domain:billing" }));
    expect(lone.getByTestId("turns").textContent).toBe("0");
    lone.unmount();
    const view = render(React.createElement(ActivityLedgerProvider, { ledger }, React.createElement(Turns, { identity: "domain:billing" })));
    expect(view.getByTestId("turns").textContent).toBe("0");
    act(() => { ledger.ingest(frame("interaction_complete", Date.now() - MIN, {}, { runId: "x" })); });
    expect(view.getByTestId("turns").textContent).toBe("1");
  });
});

describe("agent resolver", () => {
  it("keeps earlier aliases when an identity repeats them and still indexes that row's other aliases", () => {
    const resolve = createAgentResolver([
      { identity: "one", member_id: "one", agent_id: "one", session_id: " shared ", label: "One" },
      { identity: " shared ", member_id: "shared", agent_id: "shared", label: "Second Agent" },
      { member_id: " fallback ", agent_id: "fallback", label: "Third Agent" },
    ]);
    expect(resolve(" shared ")).toBe("one");
    expect(resolve("Second Agent")).toBe("shared");
    expect(resolve("SECOND_AGENT")).toBe("shared");
    expect(resolve("fallback")).toBe("fallback");
  });

  it("resolves numbered peers with a common suffix and preserves alias priority", () => {
    const resolve = createAgentResolver([
      { identity: "one", member_id: "lane-12-east", agent_id: "agent:member:12-x", label: "Ops 12 East", session_id: "run-12!" },
      { identity: "two", member_id: "lane-13-east", agent_id: "agent:member:13-x", label: "ops-12-east" },
    ]);
    expect(resolve("LANE_13_EAST")).toBe("two");
    expect(resolve("12 X")).toBe("one");
    expect(resolve("RUN12")).toBe("one");
    expect(resolve("OPS-12-EAST")).toBe("two");
    expect(resolve("ops_12_east")).toBe("one");
    expect(resolve("team9/role/13_X")).toBe("two");
    expect(resolve("team9/role/ONE")).toBe("one");
  });

  it("preserves alias precedence across suffixes, punctuation and nested peers", () => {
    const resolve = createAgentResolver([
      { identity: "one", member_id: "ops!", agent_id: "agent:member:tri-age!", label: "A-B!" },
      { identity: "two", member_id: "beta", agent_id: "b", label: "A B" },
      { identity: "three", member_id: "Ω", agent_id: "c", label: "CAFİ" },
      { identity: "team/ops", member_id: "team/ops", agent_id: "d", label: "Team ops", mob_id: "team" },
    ]);
    expect(resolve("a b")).toBe("two");
    expect(resolve("TRIAGE")).toBe("one");
    expect(resolve("ω")).toBe("three");
    expect(resolve("cafi")).toBe("three");
    expect(resolve("A_B")).toBe("one");
    expect(resolve("role/OPS/")).toBe("one");
    expect(resolve("team/role/ops")).toBe("team/ops");
    expect(resolve("team/role/OPS")).toBe("team/OPS");
    expect(resolve("a b")).toBe("two");
  });

  it("keeps the original roster and first alias when an exact lookup precedes a loose match", () => {
    const first = { identity: "identity:one", member_id: "alpha", agent_id: "a", label: "Support Desk" };
    const resolve = createAgentResolver([
      first,
      { identity: "identity:two", member_id: "beta", agent_id: "b", label: "support-desk" },
      { identity: "identity:three", member_id: "gamma", agent_id: "c", label: first.label },
    ]);
    expect(resolve("support-desk")).toBe("identity:two");
    first.label = "Renamed";
    expect(resolve("support_desk")).toBe("identity:one");
    expect(resolve("team/role/ONE")).toBe("identity:one");
    expect(resolve("renamed")).toBeUndefined();
    expect(resolve("support-desk")).toBe("identity:two");
  });
  it("matches identities, member ids, labels and comms names", () => {
    const resolve = createAgentResolver([
      { identity: "domain:support", member_id: "support-member", agent_id: "agent-1", label: "Support Triage", labels: { agent_identity: "identity:support" } },
    ]);
    for (const reference of ["domain:support", "support-member", "agent-1", "identity:support", "Support Triage", "support triage", "reference-mob/lead/support-member", "SUPPORT_MEMBER"]) {
      expect(resolve(reference), reference).toBe("domain:support");
    }
    expect(resolve("billing")).toBeUndefined();
    expect(resolve("")).toBeUndefined();
  });
});
