import React from "react";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ConsoleApp } from "../ConsoleApp";
import { CONSOLE_RPC_METHODS } from "./contract";
import {
  createTwoRootGateway, ensureAbortSignalAny,
  type FakeWorkItem, type RecordedRequest, type TwoRootGateway,
} from "./fixtures/two-root-gateway";

// What the docked WorkGraph panel asks the gateway for. By default the
// working set alone, with the finished items counted and not sent; no event
// of the ledger until a person asks for activity; and after a burst of
// signals that the ledger changed, one read and then one more after a floor,
// however many signals there were.

vi.mock("./use-voice-controller", () => ({
  useVoiceController: vi.fn(() => ({ voice: null, state: { phase: "idle", target: null, microphoneMuted: false, speakerMuted: false, error: null, notice: null } })),
}));
vi.mock("../mcp-apps/native-host", () => ({
  createNativeMcpAppsHost: vi.fn(() => ({ sandboxProxyUrl: "https://sandbox.test/sandbox.html", resolve: async () => null })),
}));

const LEDGER: FakeWorkItem[] = [
  { id: "work-open", title: "Draft the rollout plan", status: "open", revision: 1 },
  { id: "work-moving", title: "Measure the export job", status: "in_progress", revision: 3 },
  { id: "work-done", title: "Review the runbook", status: "completed", revision: 4 },
  { id: "work-dropped", title: "Rebuild the index", status: "cancelled", revision: 2 },
];

const settle = (ms = 300) => act(async () => { await new Promise((resolve) => window.setTimeout(resolve, ms)); });
const params = (request: RecordedRequest) => request.params ?? {};
const snapshots = (gateway: TwoRootGateway) => gateway.calls("meta/workgraph/snapshot").map(params);
/// The reads that ask for items (the counts ask for none).
const itemReads = (gateway: TwoRootGateway) => snapshots(gateway).filter((read) => read.limit !== 0);
const countReads = (gateway: TwoRootGateway) => snapshots(gateway).filter((read) => read.limit === 0);
const eventReads = (gateway: TwoRootGateway) => gateway.calls("meta/workgraph/events");

function gatewayWithLedger(): TwoRootGateway {
  return createTwoRootGateway({
    methods: Object.values(CONSOLE_RPC_METHODS),
    sleepers: false,
    experience: { workgraph: { available: true, can_view: true, can_manage: true } },
    workGraph: { launch: LEDGER.map((item) => ({ ...item })), hosted: [] },
  });
}

/** The console started and the WorkGraph panel docked, showing its Outline. */
async function dockWorkGraph(gateway: TwoRootGateway) {
  vi.stubGlobal("fetch", gateway.fetch);
  render(<ConsoleApp baseUrl="" />);
  await screen.findByTestId("chat-composer:planner");
  await settle(500);
  await act(async () => { fireEvent.click(await screen.findByTestId("nav:workgraph")); });
  await screen.findByTestId("workgraph-panel");
  await screen.findByTestId("workgraph-scope");
  await act(async () => { fireEvent.click(screen.getByTestId("workgraph-view-toggle:tree")); });
  await settle(300);
}

/** A turn of `planner` in which a WorkGraph tool completed `count` times: each completion is a signal that the ledger changed. */
function pushSignals(gateway: TwoRootGateway, turn: string, count: number) {
  const frame = (kind: string, payload: Record<string, unknown>) =>
    gateway.push({ identity: "planner", kind, interactionId: turn, payload });
  frame("interaction_started", { content: "Work the plan", prompt: "Work the plan" });
  for (let index = 0; index < count; index += 1) {
    frame("tool_call_requested", { id: `${turn}-${index}`, name: "workgraph_update", args: { id: "work-open" } });
    frame("tool_execution_completed", { id: `${turn}-${index}`, name: "workgraph_update", result: "{}" });
  }
}

let restoreAbortSignal = () => {};
beforeEach(() => {
  restoreAbortSignal = ensureAbortSignalAny();
  vi.stubGlobal("localStorage", window.localStorage);
  window.localStorage.clear();
  window.sessionStorage.clear();
  let pending = Promise.resolve();
  Object.defineProperty(navigator, "locks", { configurable: true, value: { request: (_key: string, callback: () => unknown) => {
    const next = pending.then(callback); pending = next.then(() => {}, () => {}); return next;
  } } });
});
afterEach(async () => {
  await act(async () => { await new Promise((resolve) => window.setTimeout(resolve, 20)); });
  cleanup(); vi.unstubAllGlobals(); restoreAbortSignal();
});

describe("what the docked WorkGraph panel reads", () => {
  it("asks for the working set and for counts of the finished items, and for no event", async () => {
    const gateway = gatewayWithLedger();
    await dockWorkGraph(gateway);

    // The items: the working set, the door's default. No finished row is asked for.
    const items = itemReads(gateway);
    expect(items.length).toBeGreaterThan(0);
    for (const read of items) {
      expect(read.limit).toBe(1000);
      expect(read.include_terminal).toBeUndefined();
      expect(read.statuses).toBeUndefined();
    }
    // The finished items: counted by status in reads that return no item.
    expect(countReads(gateway).map((read) => [read.statuses, read.include_terminal])).toEqual([
      [["completed"], true],
      [["cancelled"], true],
      [["failed"], true],
    ]);
    // The ledger's events are not read with the items.
    expect(eventReads(gateway)).toEqual([]);

    // What the person sees: the open work, and the finished items counted.
    expect(screen.getByTestId("workgraph-panel-item:work-open")).toBeTruthy();
    expect(screen.getByTestId("workgraph-panel-item:work-moving")).toBeTruthy();
    expect(screen.queryByTestId("workgraph-panel-item:work-done")).toBeNull();
    expect(screen.getByTestId("workgraph-scope").textContent).toContain("2 open items");
    expect(screen.getByTestId("workgraph-scope").textContent).toContain("2 finished items hidden (1 completed, 1 cancelled)");
  }, 20_000);

  it("reads once for a burst of signals and once more after the floor, and no event", async () => {
    const gateway = gatewayWithLedger();
    await dockWorkGraph(gateway);
    // The floor counts from the read the docking made: let it pass.
    await settle(2200);
    gateway.clear();

    await act(async () => { pushSignals(gateway, "turn-1", 40); });
    await waitFor(() => expect(itemReads(gateway).length).toBe(1), { timeout: 8000 });
    const firstSeen = Date.now();
    // Forty signals: one read of the working set. Nothing joined or left
    // it, so the finished items are not counted again.
    expect(countReads(gateway)).toEqual([]);

    // More signals right after it: they wait for the floor, two seconds
    // from the end of the first read.
    await act(async () => { pushSignals(gateway, "turn-2", 40); });
    await settle(1000);
    expect(itemReads(gateway).length).toBe(1);
    await waitFor(() => expect(itemReads(gateway).length).toBe(2), { timeout: 10_000 });
    expect(Date.now() - firstSeen).toBeGreaterThanOrEqual(1500);
    // And no third: eighty signals, two reads.
    await settle(600);
    expect(itemReads(gateway).length).toBe(2);
    expect(eventReads(gateway)).toEqual([]);
  }, 40_000);

  it("reads the finished rows when a person asks for them", async () => {
    const gateway = gatewayWithLedger();
    await dockWorkGraph(gateway);
    gateway.clear();

    await act(async () => { fireEvent.click(screen.getByTestId("workgraph-show-finished")); });
    await waitFor(() => expect(screen.getByTestId("workgraph-panel-item:work-dropped")).toBeTruthy());
    const items = itemReads(gateway);
    expect(items.length).toBe(1);
    expect(items[0].include_terminal).toBe(true);
    expect(items[0].limit).toBe(1000);
    expect(screen.getByTestId("workgraph-scope").textContent).toContain("4 items, finished ones included");
  }, 20_000);

  it("reads the ledger's events when a person opens an item, and not again on a signal", async () => {
    const gateway = gatewayWithLedger();
    await dockWorkGraph(gateway);
    expect(eventReads(gateway)).toEqual([]);

    await act(async () => { fireEvent.click(screen.getByTestId("workgraph-panel-item:work-moving")); });
    await screen.findByTestId("workgraph-drawer");
    await waitFor(() => expect(eventReads(gateway).length).toBe(1));

    await settle(2200);
    const itemsBefore = itemReads(gateway).length;
    await act(async () => { pushSignals(gateway, "turn-3", 10); });
    // The signal reads the items again, and the events are left as read.
    await waitFor(() => expect(itemReads(gateway).length).toBeGreaterThan(itemsBefore), { timeout: 8000 });
    await settle(400);
    expect(eventReads(gateway).length).toBe(1);
  }, 40_000);

  it("reads the ledger's events when a person asks for the activity", async () => {
    const gateway = gatewayWithLedger();
    await dockWorkGraph(gateway);
    expect(eventReads(gateway)).toEqual([]);

    await act(async () => { fireEvent.click(screen.getByTestId("workgraph-activity-read")); });
    await waitFor(() => expect(eventReads(gateway).length).toBe(1));
    // The read starts behind the mark the items' read gave.
    expect(typeof params(eventReads(gateway)[0]).limit).toBe("number");
  }, 20_000);
});
