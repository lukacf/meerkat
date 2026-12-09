import React from "react";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { ConsoleApp } from "../ConsoleApp";
import { __workGraphPanelTest } from "../panels/WorkGraphPanel";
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
function pushSignals(gateway: TwoRootGateway, turn: string, count: number, tool = "workgraph_update") {
  const frame = (kind: string, payload: Record<string, unknown>) =>
    gateway.push({ identity: "planner", kind, interactionId: turn, payload });
  frame("interaction_started", { content: "Work the plan", prompt: "Work the plan" });
  for (let index = 0; index < count; index += 1) {
    frame("tool_call_requested", { id: `${turn}-${index}`, name: tool, args: { id: "work-open" } });
    frame("tool_execution_completed", { id: `${turn}-${index}`, name: tool, result: "{}" });
  }
}

/** A turn of `planner` whose tool is no WorkGraph tool: other activity, and no signal about the ledger. */
const pushActivity = (gateway: TwoRootGateway, turn: string, count: number) => pushSignals(gateway, turn, count, "shell");

/** The dock panes that show the WorkGraph panel, by pane id. */
const workGraphPanes = () => screen.getAllByTestId("workgraph-panel")
  .map((node) => node.closest('[data-testid^="pane:"]')?.getAttribute("data-testid")?.slice("pane:".length) ?? "");

/** A person asks for finished items, and their rows are shown. */
async function showFinished() {
  await act(async () => { fireEvent.click(screen.getByTestId("workgraph-show-finished")); });
  await waitFor(() => expect(screen.getByTestId("workgraph-panel-item:work-dropped")).toBeTruthy());
  await settle(300);
}

let restoreAbortSignal = () => {};
beforeEach(() => {
  restoreAbortSignal = ensureAbortSignalAny();
  // The panel keeps a person's choices for the page: each row is a new page.
  __workGraphPanelTest.resetPageMemory();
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
    // The finished items: counted in two reads that return no item, every
    // item of every status and the failed ones.
    expect(countReads(gateway).map((read) => [read.statuses, read.include_terminal])).toEqual([
      [undefined, true],
      [["failed"], true],
    ]);
    // The ledger's events are not read with the items.
    expect(eventReads(gateway)).toEqual([]);

    // What the person sees: the open work, and the finished items counted.
    expect(screen.getByTestId("workgraph-panel-item:work-open")).toBeTruthy();
    expect(screen.getByTestId("workgraph-panel-item:work-moving")).toBeTruthy();
    expect(screen.queryByTestId("workgraph-panel-item:work-done")).toBeNull();
    expect(screen.getByTestId("workgraph-scope").textContent).toContain("2 open items");
    expect(screen.getByTestId("workgraph-scope").textContent).toContain("2 finished items hidden");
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

  it("counts the finished items again at a signal about the ledger once the last count is a minute old", async () => {
    const gateway = gatewayWithLedger();
    await dockWorkGraph(gateway);
    await settle(2200);
    gateway.clear();

    // A signal about the ledger soon after the count, and nothing joined
    // or left the working set: the working set alone.
    await act(async () => { pushSignals(gateway, "turn-soon", 3); });
    await waitFor(() => expect(itemReads(gateway).length).toBe(1), { timeout: 8000 });
    await settle(400);
    expect(countReads(gateway)).toEqual([]);

    // The clock says a minute and more has passed since the count.
    const clock = Date.now.bind(Date);
    const later = vi.spyOn(Date, "now").mockImplementation(() => clock() + 61_000);
    try {
      // Other activity owes a refresh, and counts nothing for the age: it
      // does not say that the ledger changed.
      await act(async () => { pushActivity(gateway, "turn-other", 3); });
      await waitFor(() => expect(itemReads(gateway).length).toBe(2), { timeout: 8000 });
      await settle(400);
      expect(countReads(gateway)).toEqual([]);

      // A signal about the ledger: the working set, and the two counts,
      // though no item joined or left it.
      await settle(2200);
      await act(async () => { pushSignals(gateway, "turn-late", 3); });
      await waitFor(() => expect(itemReads(gateway).length).toBe(3), { timeout: 8000 });
      await waitFor(() => expect(countReads(gateway).length).toBe(2), { timeout: 8000 });

      // Counted just now: the next signal reads the working set alone again.
      await settle(2200);
      await act(async () => { pushSignals(gateway, "turn-again", 3); });
      await waitFor(() => expect(itemReads(gateway).length).toBe(4), { timeout: 8000 });
      await settle(400);
      expect(countReads(gateway).length).toBe(2);
    } finally {
      later.mockRestore();
    }
  }, 60_000);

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

  it("reads the finished rows and nothing beside them when a person asks, also after the activity was read", async () => {
    const gateway = gatewayWithLedger();
    await dockWorkGraph(gateway);
    await act(async () => { fireEvent.click(screen.getByTestId("workgraph-activity-read")); });
    await waitFor(() => expect(eventReads(gateway).length).toBe(1));
    await settle(300);
    gateway.clear();

    await showFinished();
    // One read, of the rows a person asked for. The finished items are not
    // counted (the rows say), and the activity is not read again: the
    // refresh button reads it anew, a pane's wish does not.
    expect(snapshots(gateway).map((read) => [read.include_terminal, read.limit])).toEqual([[true, 1000]]);
    expect(eventReads(gateway)).toEqual([]);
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

describe("what a WorkGraph pane that closes, is built anew or is docked again reads", () => {
  /// What each request for items asked for.
  const asked = (gateway: TwoRootGateway) => snapshots(gateway).map((read) => [read.include_terminal, read.limit]);

  it("asks the gateway for nothing when the pane closes with finished items shown", async () => {
    const gateway = gatewayWithLedger();
    await dockWorkGraph(gateway);
    await showFinished();
    gateway.clear();

    await act(async () => { fireEvent.click(screen.getByTestId(`pane-close:${workGraphPanes()[0]}`)); });
    await settle(1500);
    expect(screen.queryByTestId("workgraph-panel")).toBeNull();
    // The pane took its wish for finished rows with it, and nobody is left
    // to read for.
    expect(asked(gateway)).toEqual([]);
  }, 20_000);

  it("reads what is on screen once when a split rebuilds the pane, and nothing for its wish", async () => {
    const gateway = gatewayWithLedger();
    await dockWorkGraph(gateway);
    await showFinished();
    const before = screen.getByTestId("workgraph-panel");
    gateway.clear();

    // A split makes a second pane of the panel, and the dock builds the
    // first anew: the old pane's wish goes and two new ones come.
    await act(async () => { fireEvent.click(screen.getByTestId(`pane-split-right:${workGraphPanes()[0]}`)); });
    await settle(1500);
    const panes = screen.getAllByTestId("workgraph-panel");
    expect(panes.length).toBe(2);
    expect(panes.includes(before)).toBe(false);
    // The console refreshes what is on screen when the layout changes: one
    // read of the items, finished ones included. No wish read anything.
    expect(asked(gateway)).toEqual([[true, 1000]]);
    for (const pane of panes) expect(within(pane).getByTestId("workgraph-panel-item:work-dropped")).toBeTruthy();

    // One of the two closes and the dock builds the other anew: again the
    // one read of a changed layout.
    gateway.clear();
    await act(async () => { fireEvent.click(screen.getByTestId(`pane-close:${workGraphPanes()[1]}`)); });
    await settle(1500);
    expect(screen.getAllByTestId("workgraph-panel").length).toBe(1);
    expect(asked(gateway)).toEqual([[true, 1000]]);
    expect(screen.getByTestId("workgraph-panel-item:work-dropped")).toBeTruthy();
  }, 30_000);

  it("reads the finished rows once for two panes, and reads less by itself once no pane shows them", async () => {
    const gateway = gatewayWithLedger();
    await dockWorkGraph(gateway);
    await act(async () => { fireEvent.click(screen.getByTestId(`pane-split-right:${workGraphPanes()[0]}`)); });
    await settle(1500);
    const [first, second] = screen.getAllByTestId("workgraph-panel");
    const shows = (pane: HTMLElement) => within(pane).queryByTestId("workgraph-panel-item:work-dropped") !== null;
    const toggle = async (pane: HTMLElement) => {
      await act(async () => { fireEvent.click(within(pane).getByTestId("workgraph-show-finished")); });
      await settle(1200);
    };
    gateway.clear();

    // The first pane asks for finished items: one read of every status.
    await toggle(first);
    expect(asked(gateway)).toEqual([[true, 1000]]);
    expect([shows(first), shows(second)]).toEqual([true, false]);
    // The second pane asks too: the rows are held, nothing is read.
    await toggle(second);
    expect(asked(gateway)).toEqual([[true, 1000]]);
    expect([shows(first), shows(second)]).toEqual([true, true]);

    // One pane hides them, then the other: no read either time. The rows
    // are hidden from what is held.
    gateway.clear();
    await toggle(first);
    await toggle(second);
    expect(asked(gateway)).toEqual([]);
    expect([shows(first), shows(second)]).toEqual([false, false]);

    // The next refresh a signal owes reads the working set, and counts the
    // finished items it no longer reads.
    await act(async () => { pushSignals(gateway, "turn-less", 3); });
    await waitFor(() => expect(itemReads(gateway).length).toBe(1), { timeout: 8000 });
    await settle(400);
    expect(itemReads(gateway)[0].include_terminal).toBeUndefined();
    expect(countReads(gateway).length).toBe(2);
    expect(within(first).getByTestId("workgraph-scope").textContent).toContain("2 finished items hidden");
  }, 40_000);

  it("reads the working set once, and counts nothing, when only the layout changed", async () => {
    const gateway = gatewayWithLedger();
    await dockWorkGraph(gateway);
    gateway.clear();

    // A split with finished items hidden: the panel stays on screen, so the
    // refresh a change of layout owes it reads what a signal's would. No
    // item joined or left the working set: the finished items are not
    // counted again.
    await act(async () => { fireEvent.click(screen.getByTestId(`pane-split-right:${workGraphPanes()[0]}`)); });
    await settle(1500);
    expect(screen.getAllByTestId("workgraph-panel").length).toBe(2);
    expect(asked(gateway)).toEqual([[undefined, 1000]]);

    // Both panes close, and the panel is docked anew: nothing was read
    // while it was away, so this read counts the finished items again.
    await act(async () => { fireEvent.click(screen.getByTestId(`pane-close:${workGraphPanes()[1]}`)); });
    await settle(1200);
    await act(async () => { fireEvent.click(screen.getByTestId(`pane-close:${workGraphPanes()[0]}`)); });
    await settle(1200);
    expect(screen.queryByTestId("workgraph-panel")).toBeNull();
    gateway.clear();
    await act(async () => { fireEvent.click(await screen.findByTestId("nav:workgraph")); });
    await screen.findByTestId("workgraph-scope");
    await settle(1200);
    expect(asked(gateway)).toEqual([[undefined, 1000], [true, 0], [true, 0]]);
  }, 40_000);
});

describe("an item that finished while its drawer is open", () => {
  it("stays through a failed read of it, and goes when the WorkGraph refuses it", async () => {
    const gateway = gatewayWithLedger();
    await dockWorkGraph(gateway);
    await act(async () => { fireEvent.click(screen.getByTestId("workgraph-panel-item:work-moving")); });
    await screen.findByTestId("workgraph-drawer");
    const byId = () => gateway.calls("meta/workgraph/get").length;
    expect(byId()).toBe(0);
    /// A signal that the ledger changed, once the floor behind the last read has passed.
    const signal = async (turn: string) => {
      await settle(2200);
      await act(async () => { pushSignals(gateway, turn, 3); });
    };

    // The item is completed: it left the working set, and the refresh
    // reads it by its id.
    gateway.set({ workGraph: {
      launch: LEDGER.map((item) => (item.id === "work-moving" ? { ...item, status: "completed", revision: 4 } : { ...item })),
      hosted: [],
    } });
    await signal("turn-finished");
    await waitFor(() => expect(byId()).toBe(1), { timeout: 8000 });
    await waitFor(() => expect(screen.getByTestId("workgraph-drawer").textContent).toContain("Completed"));

    // A gateway fault on the read of the item says nothing about the item:
    // the drawer stays as it was.
    gateway.set({ workGraphItemReadFault: { code: -32000, message: "internal error" } });
    await signal("turn-fault");
    await waitFor(() => expect(byId()).toBe(2), { timeout: 8000 });
    await settle(400);
    expect(screen.getByTestId("workgraph-drawer").textContent).toContain("Measure the export job");

    // So does the WorkGraph being unavailable for that read.
    gateway.set({ workGraphItemReadFault: { code: -32041, message: "workgraph unavailable", data: { kind: "workgraph_unavailable" } } });
    await signal("turn-unavailable");
    await waitFor(() => expect(byId()).toBe(3), { timeout: 8000 });
    await settle(400);
    expect(screen.getByTestId("workgraph-drawer").textContent).toContain("Measure the export job");

    // The WorkGraph refuses the item (it holds none for this person): the
    // drawer closes, and the item is not asked for again.
    const detail = "work item work-moving not found in realm 'realm-1' namespace 'default'";
    gateway.set({ workGraphItemReadFault: { code: -32000, message: detail, data: { kind: "workgraph_error", detail } } });
    await signal("turn-refused");
    await waitFor(() => expect(screen.queryByTestId("workgraph-drawer")).toBeNull(), { timeout: 8000 });
    expect(byId()).toBe(4);
    const reads = itemReads(gateway).length;
    await signal("turn-after");
    await waitFor(() => expect(itemReads(gateway).length).toBeGreaterThan(reads), { timeout: 8000 });
    await settle(400);
    expect(byId()).toBe(4);
  }, 90_000);

  it("is gone while the first read of it fails, and comes back by itself when a read gives it", async () => {
    const gateway = gatewayWithLedger();
    await dockWorkGraph(gateway);
    await act(async () => { fireEvent.click(screen.getByTestId("workgraph-panel-item:work-moving")); });
    await screen.findByTestId("workgraph-drawer");
    const byId = () => gateway.calls("meta/workgraph/get").length;
    const signal = async (turn: string) => {
      await settle(2200);
      await act(async () => { pushSignals(gateway, turn, 3); });
    };

    // The item is completed, and the first read of it by its id fails: no
    // read by id ever gave a copy, and the row the working set held said
    // "in progress", which is no longer so. The drawer closes.
    gateway.set({
      workGraph: {
        launch: LEDGER.map((item) => (item.id === "work-moving" ? { ...item, status: "completed", revision: 4 } : { ...item })),
        hosted: [],
      },
      workGraphItemReadFault: { code: -32000, message: "internal error" },
    });
    await signal("turn-first-failure");
    await waitFor(() => expect(byId()).toBe(1), { timeout: 8000 });
    await waitFor(() => expect(screen.queryByTestId("workgraph-drawer")).toBeNull());
    expect(screen.queryByTestId("workgraph-panel-item:work-moving")).toBeNull();

    // The pane still has the item open: the next refresh reads it again,
    // and its drawer is back without a click.
    gateway.set({ workGraphItemReadFault: null });
    await signal("turn-answered");
    await waitFor(() => expect(byId()).toBe(2), { timeout: 8000 });
    await waitFor(() => expect(screen.getByTestId("workgraph-drawer").textContent).toContain("Completed"));
  }, 60_000);
});
