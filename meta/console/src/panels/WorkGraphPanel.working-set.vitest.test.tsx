import React from "react";
import { fireEvent, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { WorkGraphWireEdge, WorkGraphWireEvent, WorkGraphWireItem } from "../types";
import { NavigationFocusProvider } from "../lib/navigation-focus";
import { WorkGraphPanel } from "./WorkGraphPanel";
import type { WorkGraphPanelData } from "./WorkGraphPanel";

// The panel over the working set: its host read the unfinished items alone
// and the runtime counted the finished ones. The panel counts what it does
// not hold from those counts, asks its host for finished rows when a person
// wants them, and asks for the ledger's events when a person asks for the
// activity or opens an item.

function item(id: string, minute: number, overrides: Partial<WorkGraphWireItem> = {}): WorkGraphWireItem {
  const at = new Date(Date.parse("2026-11-18T09:00:00Z") + minute * 60_000).toISOString();
  return { id, title: id, status: "open", revision: 1, created_at: at, updated_at: at, ...overrides };
}
const parent = (child: string, of: string): WorkGraphWireEdge => ({ kind: "parent", from_id: child, to_id: of });

/// The unfinished items of a ledger that also holds seven finished ones.
const LIVE: WorkGraphWireItem[] = [
  item("ship", 10, { title: "Ship the release", status: "in_progress" }),
  item("build", 11, { title: "Build the binaries", status: "in_progress" }),
  item("sign", 13, { title: "Sign the binaries", status: "blocked" }),
  item("tag", 14, { title: "Tag the commit" }),
  item("triage", 20, { title: "Triage the inbox" }),
];
const LIVE_EDGES: WorkGraphWireEdge[] = [
  parent("build", "ship"),
  parent("sign", "ship"),
  parent("tag", "ship"),
  { kind: "blocks", from_id: "build", to_id: "sign" },
];
const FINISHED: WorkGraphWireItem[] = [
  item("notes", 12, { title: "Write the notes", status: "completed" }),
  item("old-fix", 15, { title: "Backport the fix", status: "cancelled" }),
];

function workingSet(overrides: Partial<WorkGraphPanelData> = {}): WorkGraphPanelData {
  return {
    items: LIVE,
    edges: LIVE_EDGES,
    attention: [],
    events: [],
    capturedAt: "2026-11-18T12:00:00Z",
    readyItemIds: ["tag", "triage"],
    finishedHeld: false,
    finishedCounts: { completed: 5, cancelled: 1, failed: 1 },
    activity: { state: "unread", cut: false, readAt: null },
    unavailable: false,
    denied: false,
    error: null,
    ...overrides,
  };
}

function mount(snapshot: WorkGraphPanelData) {
  const onWantFinished = vi.fn();
  const onReadActivity = vi.fn();
  const element = (next: WorkGraphPanelData) => (
    <WorkGraphPanel data={next} canManage={false} onRefresh={() => {}} onWantFinished={onWantFinished} onReadActivity={onReadActivity} />
  );
  const view = render(element(snapshot));
  fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  return { view, onWantFinished, onReadActivity, update: (next: WorkGraphPanelData) => view.rerender(element(next)) };
}

type View = ReturnType<typeof mount>["view"];
const scope = (view: View) => view.getByTestId("workgraph-scope").textContent ?? "";
const text = (view: View, id: string) => (view.getByTestId(id).textContent ?? "").replace(/\s+/g, " ");

/// The panel keeps a person's choices for the page: put them back.
function rest(view: View) {
  const finished = view.queryByTestId("workgraph-show-finished");
  if (finished?.getAttribute("aria-pressed") === "true") fireEvent.click(finished);
  for (const button of Array.from(view.container.querySelectorAll('[data-testid^="workgraph-goal-finished:"][aria-expanded="true"]'))) {
    fireEvent.click(button);
  }
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe("WorkGraph panel over the working set", () => {
  it("counts the finished items it does not hold from the runtime's counts", () => {
    const { view, onWantFinished } = mount(workingSet());
    // Five open items here; seven finished ones the runtime counted.
    expect(scope(view)).toBe("5 open items · 7 finished items hidden (5 completed, 1 cancelled, 1 failed)");
    expect(text(view, "workgraph-summary")).toContain("12 items");
    expect(text(view, "workgraph-summary")).toContain("1 failed");
    // Done counts the completed ones of the whole ledger.
    const done = text(view, "workgraph-glance:done");
    expect(done).toContain("5");
    expect(done).toContain("12");
    expect(done).toContain("1 cancelled · 1 failed");
    // A goal's card counts its open items: how many are done is not known
    // without the finished rows.
    const goal = text(view, "workgraph-panel-item:ship");
    expect(goal).toContain("3 open");
    expect(goal).not.toContain("done");
    // No finished row was asked for.
    expect(onWantFinished.mock.calls).toEqual([[false]]);
  });

  it("asks its host for the finished rows when a person shows them, and says so until they arrive", () => {
    const { view, onWantFinished, update } = mount(workingSet());
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    expect(onWantFinished).toHaveBeenLastCalledWith(true);
    expect(scope(view)).toBe("5 open items · reading finished items…");
    // The rows arrived.
    update(workingSet({ items: [...LIVE, ...FINISHED], edges: [...LIVE_EDGES, parent("notes", "ship"), parent("old-fix", "ship")], finishedHeld: true, finishedCounts: null }));
    expect(scope(view)).toBe("7 items, finished ones included");
    expect(text(view, "workgraph-panel-item:ship")).toContain("1 of 4 done");
    rest(view);
    expect(onWantFinished).toHaveBeenLastCalledWith(false);
  });

  it("offers a goal's finished items without a count, and asks for the rows", () => {
    const { view, onWantFinished } = mount(workingSet());
    const offer = view.getByTestId("workgraph-goal-finished:ship");
    expect(offer.textContent).toBe("Show finished items");
    fireEvent.click(offer);
    expect(onWantFinished).toHaveBeenLastCalledWith(true);
    rest(view);
    expect(onWantFinished).toHaveBeenLastCalledWith(false);
  });

  it("counts what is shown as items, not as open items, once a goal's finished items are opened", () => {
    const withFinished = workingSet({
      items: [...LIVE, ...FINISHED],
      edges: [...LIVE_EDGES, parent("notes", "ship"), parent("old-fix", "ship")],
      finishedHeld: true,
      finishedCounts: null,
    });
    const { view } = mount(withFinished);
    expect(scope(view)).toBe("5 open items · 2 finished items hidden (1 completed, 1 cancelled)");
    const offer = view.getByTestId("workgraph-goal-finished:ship");
    expect(offer.textContent).toBe("Show 2 finished items");
    fireEvent.click(offer);
    expect(scope(view)).toBe("7 items");
    rest(view);
  });

  it("offers no finished items where the runtime counted none", () => {
    const { view } = mount(workingSet({ finishedCounts: { completed: 0, cancelled: 0, failed: 0 } }));
    expect(scope(view)).toBe("5 open items");
    expect(view.queryByTestId("workgraph-goal-finished:ship")).toBeNull();
    expect(view.queryByTestId("workgraph-show-finished")).toBeNull();
  });

  it("says there is no open work when every item finished, from the counts alone", () => {
    const { view, onWantFinished } = mount(workingSet({ items: [], edges: [], readyItemIds: [], finishedCounts: { completed: 3, cancelled: 0, failed: 0 } }));
    const state = view.getByTestId("workgraph-nothing-shown");
    expect(state.textContent).toContain("No open work");
    expect(state.textContent).toContain("3 finished items hidden");
    expect(view.queryByTestId("workgraph-empty")).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Show finished items" }));
    expect(onWantFinished).toHaveBeenLastCalledWith(true);
    rest(view);
  });

  it("says the ledger is empty when it holds no open item and the runtime counts no finished one", () => {
    const { view } = mount(workingSet({ items: [], edges: [], readyItemIds: [], finishedCounts: { completed: 0, cancelled: 0, failed: 0 } }));
    expect(view.getByTestId("workgraph-empty")).toBeTruthy();
    expect(view.queryByTestId("workgraph-nothing-shown")).toBeNull();
  });

  it("says finished items are hidden when the runtime did not count them", () => {
    const { view } = mount(workingSet({ finishedCounts: null }));
    expect(scope(view)).toBe("5 open items · finished items hidden");
    expect(text(view, "workgraph-summary")).toContain("5 open items");
    expect(view.getByTestId("workgraph-show-finished")).toBeTruthy();
  });

  it("says how many open items it holds when more are open than one read returns", () => {
    const { view } = mount(workingSet({ truncated: true, liveTotal: 1500, liveComplete: false }));
    expect(text(view, "workgraph-truncated")).toBe(
      "Showing 5 of 1500 open items: more are open than one read returns. The figures count the ones shown.",
    );
  });
});

describe("WorkGraph panel, a link to an item the working set does not hold", () => {
  const withFinished = () => workingSet({
    items: [...LIVE, ...FINISHED],
    edges: [...LIVE_EDGES, parent("notes", "ship"), parent("old-fix", "ship")],
    finishedHeld: true,
    finishedCounts: null,
  });
  function follow(id: string) {
    const onWantFinished = vi.fn();
    const element = (snapshot: WorkGraphPanelData) => (
      <NavigationFocusProvider value={{ request: { kind: "work-item", id, serial: 3 }, done: () => {} }}>
        <WorkGraphPanel data={snapshot} canManage={false} onRefresh={() => {}} onWantFinished={onWantFinished} />
      </NavigationFocusProvider>
    );
    const view = render(element(workingSet()));
    return { view, onWantFinished, update: (snapshot: WorkGraphPanelData) => view.rerender(element(snapshot)) };
  }
  const drawerTitle = (view: View) =>
    view.queryByTestId("workgraph-graph-detail")?.querySelector(".workgraph-graph__detail-title")?.textContent ?? null;

  it("asks for the finished rows, opens the item when they arrive, and keeps them while it is open", () => {
    const { view, onWantFinished, update } = follow("notes");
    // The working set does not hold the item: nothing is open yet.
    expect(onWantFinished).toHaveBeenLastCalledWith(true);
    expect(drawerTitle(view)).toBe(null);
    update(withFinished());
    expect(drawerTitle(view)).toBe("Write the notes");
    // Finished items stay hidden for the rest of the panel.
    expect(view.getByTestId("workgraph-show-finished").getAttribute("aria-pressed")).toBe("false");
    // The open item is finished: its row is still wanted, or the next read
    // of the working set would close its drawer.
    expect(onWantFinished).toHaveBeenLastCalledWith(true);
    fireEvent.click(view.getByRole("button", { name: /close/i }));
    expect(onWantFinished).toHaveBeenLastCalledWith(false);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });

  it("stops asking when a read that holds the finished rows does not hold the item", () => {
    const { view, onWantFinished, update } = follow("gone");
    expect(onWantFinished).toHaveBeenLastCalledWith(true);
    update(withFinished());
    expect(onWantFinished).toHaveBeenLastCalledWith(false);
    expect(drawerTitle(view)).toBe(null);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });
});

describe("WorkGraph panel activity", () => {
  const event = (seq: number, itemId: string): WorkGraphWireEvent => ({ seq, item_id: itemId, kind: "item_updated", at: "2026-11-18T11:00:00Z" });

  it("offers the activity until it is read, and asks its host for it", () => {
    const { view, onReadActivity } = mount(workingSet());
    // Nothing was read: the panel does not say that nothing happened.
    expect(view.container.textContent).not.toContain("No activity yet");
    fireEvent.click(view.getByTestId("workgraph-activity-read"));
    expect(onReadActivity).toHaveBeenCalledTimes(1);
  });

  it("says that the activity is being read, and then lists it", () => {
    const { view, update } = mount(workingSet({ activity: { state: "reading", cut: false, readAt: null } }));
    expect(view.getByTestId("workgraph-activity-reading")).toBeTruthy();
    update(workingSet({ events: [event(9, "tag"), event(8, "build")], activity: { state: "read", cut: false, readAt: Date.now() } }));
    expect(view.queryByTestId("workgraph-activity-reading")).toBeNull();
    expect(view.getByTestId("workgraph-activity").textContent).toContain("Tag the commit");
    // Read again is the person's to ask.
    expect(view.getByTestId("workgraph-activity-reread")).toBeTruthy();
  });

  it("never says no activity for a read that was cut", () => {
    const { view } = mount(workingSet({ activity: { state: "read", cut: true, readAt: Date.now() } }));
    expect(view.container.textContent).toContain("Activity was not read in full.");
    expect(view.container.textContent).not.toContain("No activity yet");
  });

  it("says no activity when a whole read gave none", () => {
    const { view } = mount(workingSet({ activity: { state: "read", cut: false, readAt: Date.now() } }));
    expect(view.container.textContent).toContain("No activity yet");
  });

  it("asks for the activity when an item is opened, and not again while that read is fresh", () => {
    const { view, onReadActivity, update } = mount(workingSet());
    fireEvent.click(view.getByTestId("workgraph-panel-item:tag"));
    expect(view.getByTestId("workgraph-drawer")).toBeTruthy();
    expect(onReadActivity).toHaveBeenCalledTimes(1);
    // The drawer says the read is under way, never that the item has none.
    update(workingSet({ activity: { state: "reading", cut: false, readAt: null } }));
    expect(view.getByTestId("workgraph-drawer-activity-state").textContent).toBe("Reading activity…");
    // Read a moment ago: another item opens on the same read.
    update(workingSet({ events: [event(9, "tag")], activity: { state: "read", cut: false, readAt: Date.now() } }));
    fireEvent.click(view.getByTestId("workgraph-panel-item:triage"));
    expect(onReadActivity).toHaveBeenCalledTimes(1);
    expect(view.getByTestId("workgraph-drawer").textContent).toContain("No activity in the recent window.");
  });

  it("asks again when an item is opened long after the last read", () => {
    const longAgo = Date.now() - 5 * 60_000;
    const { view, onReadActivity } = mount(workingSet({ activity: { state: "read", cut: false, readAt: longAgo } }));
    fireEvent.click(view.getByTestId("workgraph-panel-item:tag"));
    expect(onReadActivity).toHaveBeenCalledTimes(1);
  });

  it("asks a host that hands the events over for nothing", () => {
    const onReadActivity = vi.fn();
    const legacy = workingSet({ finishedHeld: undefined, finishedCounts: undefined, activity: undefined });
    const view = render(<WorkGraphPanel data={legacy} canManage={false} onRefresh={() => {}} onReadActivity={onReadActivity} />);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
    expect(view.queryByTestId("workgraph-activity-read")).toBeNull();
    expect(view.container.textContent).toContain("No activity yet");
    fireEvent.click(view.getByTestId("workgraph-panel-item:tag"));
    expect(onReadActivity).not.toHaveBeenCalled();
  });
});
