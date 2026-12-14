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
    finishedCounts: { total: 7, failed: 1 },
    activity: { state: "unread", cut: false, readAt: null },
    unavailable: false,
    denied: false,
    error: null,
    ...overrides,
  };
}

function mount(snapshot: WorkGraphPanelData) {
  const onWantFinished = vi.fn();
  const onKeepItem = vi.fn();
  const onReadMore = vi.fn();
  const onReadActivity = vi.fn();
  const element = (next: WorkGraphPanelData) => (
    <WorkGraphPanel
      data={next}
      canManage={false}
      onRefresh={() => {}}
      onWantFinished={onWantFinished}
      onKeepItem={onKeepItem}
      onReadMore={onReadMore}
      onReadActivity={onReadActivity}
    />
  );
  const view = render(element(snapshot));
  fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  return { view, onWantFinished, onKeepItem, onReadActivity, onReadMore, update: (next: WorkGraphPanelData) => view.rerender(element(next)) };
}

type View = ReturnType<typeof mount>["view"];
const scope = (view: View) => view.getByTestId("workgraph-scope").textContent ?? "";
const text = (view: View, id: string) => (view.getByTestId(id).textContent ?? "").replace(/\s+/g, " ");
/// What a pane last told its host: the first argument of the last call
/// (the second names the pane).
const wants = (spy: ReturnType<typeof vi.fn>) => spy.mock.calls[spy.mock.calls.length - 1]?.[0];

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
    expect(scope(view)).toBe("5 open items · 7 finished items hidden (1 failed)");
    expect(text(view, "workgraph-summary")).toContain("12 items");
    expect(text(view, "workgraph-summary")).toContain("1 failed");
    // The runtime says how many finished and how many of those failed,
    // not how each one ended: the figure reads Finished, not Done.
    const done = text(view, "workgraph-glance:done");
    expect(done).toContain("Finished");
    expect(done).toContain("7");
    expect(done).toContain("12");
    expect(done).toContain("1 failed");
    // A goal's card counts its open items: how many are done is not known
    // without the finished rows.
    const goal = text(view, "workgraph-panel-item:ship");
    expect(goal).toContain("3 open");
    expect(goal).not.toContain("done");
    // No finished row was asked for.
    expect(onWantFinished.mock.calls.map((call) => call[0])).toEqual([false]);
  });

  it("asks its host for the finished rows when a person shows them, and says so until they arrive", () => {
    const { view, onWantFinished, update } = mount(workingSet());
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    expect(wants(onWantFinished)).toBe(true);
    expect(scope(view)).toBe("5 open items · reading finished items…");
    // The rows arrived.
    update(workingSet({ items: [...LIVE, ...FINISHED], edges: [...LIVE_EDGES, parent("notes", "ship"), parent("old-fix", "ship")], finishedHeld: true, finishedCounts: null }));
    expect(scope(view)).toBe("7 items, finished ones included");
    expect(text(view, "workgraph-panel-item:ship")).toContain("1 of 4 done");
    rest(view);
    expect(wants(onWantFinished)).toBe(false);
  });

  it("never describes a partially loaded goal as complete after hiding finished work", () => {
    const { view, update } = mount(workingSet());
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    const partial = workingSet({
      items: [LIVE[0], FINISHED[0]], edges: [parent("notes", "ship")], readyItemIds: [],
      finishedHeld: true, finishedCounts: { total: 2, failed: 1 }, truncated: true,
      more: true, liveComplete: true, total: 3, liveTotal: 1,
    });
    update(partial);
    expect(text(view, "workgraph-truncated")).toContain("1 failure is outside this page");
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    expect(view.queryByTestId("workgraph-load-more")).toBeNull();
    expect(text(view, "workgraph-panel-item:ship")).not.toContain("1 of 1 done");
    expect(text(view, "workgraph-goal-finished:ship")).toBe("Show finished items");
    fireEvent.click(view.getByTestId("workgraph-goal-open:ship"));
    expect(text(view, "workgraph-graph-detail")).not.toContain("1 of 1 done");
    expect(text(view, "workgraph-drawer:progress")).not.toContain("1 done");
    expect(text(view, "workgraph-drawer:progress")).toContain("history is incomplete");
    // The same loaded rows now cover the whole ledger. The projection must
    // invalidate even when no item's revision changed.
    update({ ...partial, truncated: false, more: false, total: 2, finishedCounts: null });
    expect(text(view, "workgraph-panel-item:ship")).toContain("1 of 1 done");
    expect(text(view, "workgraph-graph-detail")).toContain("1 of 1 done");
    rest(view);
  });

  it("shows a count, not currency, when work both finished today and failed", () => {
    const { view } = mount(workingSet({
      items: [...LIVE, { ...FINISHED[0], terminal_at: new Date().toISOString() }, item("fault", 16, { status: "failed" })],
      finishedHeld: true, finishedCounts: null,
    }));
    expect(text(view, "workgraph-glance:done")).toContain("1 failed");
    expect(text(view, "workgraph-glance:done")).toContain("+1 today");
    rest(view);
  });

  it("offers a goal's finished items without a count, and asks for the rows", () => {
    const { view, onWantFinished } = mount(workingSet());
    const offer = view.getByTestId("workgraph-goal-finished:ship");
    expect(offer.textContent).toBe("Show finished items");
    fireEvent.click(offer);
    expect(wants(onWantFinished)).toBe(true);
    rest(view);
    expect(wants(onWantFinished)).toBe(false);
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
    const { view } = mount(workingSet({ finishedCounts: { total: 0, failed: 0 } }));
    expect(scope(view)).toBe("5 open items");
    expect(view.queryByTestId("workgraph-goal-finished:ship")).toBeNull();
    expect(view.queryByTestId("workgraph-show-finished")).toBeNull();
  });

  it("says there is no open work when every item finished, from the counts alone", () => {
    const { view, onWantFinished } = mount(workingSet({ items: [], edges: [], readyItemIds: [], finishedCounts: { total: 3, failed: 0 } }));
    const state = view.getByTestId("workgraph-nothing-shown");
    expect(state.textContent).toContain("No open work");
    expect(state.textContent).toContain("3 finished items hidden");
    expect(view.queryByTestId("workgraph-empty")).toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Show finished items" }));
    expect(wants(onWantFinished)).toBe(true);
    rest(view);
  });

  it("says the ledger is empty when it holds no open item and the runtime counts no finished one", () => {
    const { view } = mount(workingSet({ items: [], edges: [], readyItemIds: [], finishedCounts: { total: 0, failed: 0 } }));
    expect(view.getByTestId("workgraph-empty")).toBeTruthy();
    expect(view.queryByTestId("workgraph-nothing-shown")).toBeNull();
  });

  it("says finished items are hidden when the runtime did not count them", () => {
    const { view } = mount(workingSet({ finishedCounts: null }));
    expect(scope(view)).toBe("5 open items · finished items hidden");
    expect(text(view, "workgraph-summary")).toContain("5 open items");
    expect(view.getByTestId("workgraph-show-finished")).toBeTruthy();
  });

  it("exposes the same status controls on the tiles and can read failures from the count", () => {
    const { view, onWantFinished, update } = mount(workingSet());
    for (const status of ["in_progress", "ready", "blocked"]) {
      const tile = view.getByTestId("workgraph-glance:" + status);
      const chip = view.getByTestId("workgraph-filter:" + status);
      fireEvent.click(tile);
      expect(chip.getAttribute("aria-pressed")).toBe("true");
      fireEvent.click(chip);
      expect(tile.getAttribute("aria-pressed")).toBe("false");
    }
    const failures = view.getByTestId("workgraph-glance-failures");
    fireEvent.click(failures);
    expect(wants(onWantFinished)).toBe(true);
    update(workingSet({ finishedHeld: true, items: [...LIVE, ...FINISHED, item("fault", 10, { status: "failed" })] }));
    expect(view.getByTestId("workgraph-filter:failed").getAttribute("aria-pressed")).toBe("true");
    expect(view.getByTestId("workgraph-panel-item:fault")).toBeTruthy();
    expect(view.queryByTestId("workgraph-panel-item:notes")).toBeNull();
    rest(view);
  });

  it("offers a continuation only for verified cursors and keeps the loaded set searchable", () => {
    const partial = workingSet({ truncated: true, liveTotal: 1500, liveComplete: false, more: true });
    const { view, onReadMore, update } = mount(partial);
    expect(text(view, "workgraph-summary")).toContain("12 of 1,507 items");
    const more = view.getByTestId("workgraph-load-more");
    more.focus();
    fireEvent.click(more);
    expect(onReadMore).toHaveBeenCalledTimes(1);
    update({ ...partial, readingMore: true });
    expect(more.getAttribute("aria-busy")).toBe("true");
    fireEvent.click(more);
    expect(onReadMore).toHaveBeenCalledTimes(1);
    update({ ...partial, moved: true });
    expect(view.queryByTestId("workgraph-load-more")).toBeNull();
    expect(text(view, "workgraph-truncated")).toContain("Refresh");
    expect(document.activeElement).toBe(view.getByTestId("workgraph-search"));
    update(workingSet());
    expect(view.queryByTestId("workgraph-truncated")).toBeNull();
  });

  it("keeps the original total when a partial page contains no finished rows", () => {
    const { view, update } = mount(workingSet());
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    update(workingSet({ finishedHeld: true, finishedCounts: null, truncated: true, total: 1738, liveTotal: 5, liveComplete: true, more: true }));
    expect(text(view, "workgraph-summary")).toContain("5 of 1,738 items");
    expect(text(view, "workgraph-truncated")).toContain("Only open items loaded");
    expect(scope(view)).toContain("5 items loaded");
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    expect(scope(view)).toContain("1,733 finished items hidden");
    expect(view.queryByTestId("workgraph-load-more")).toBeNull();
    expect(view.getByTestId("workgraph-show-finished")).toBeTruthy();
  });

  it("says how many open items it holds when more are open than one read returns", () => {
    const { view } = mount(workingSet({ truncated: true, liveTotal: 1500, liveComplete: false }));
    expect(text(view, "workgraph-truncated")).toBe(
      "Showing 5 of 1,500 open items. Counts and search cover loaded items.",
    );
  });
});

describe("WorkGraph panel, the item a person has open", () => {
  const NOTES = FINISHED[0];
  function follow(id: string) {
    const onWantFinished = vi.fn();
    const onKeepItem = vi.fn();
    const element = (snapshot: WorkGraphPanelData) => (
      <NavigationFocusProvider value={{ request: { kind: "work-item", id, serial: 3 }, done: () => {} }}>
        <WorkGraphPanel data={snapshot} canManage={false} onRefresh={() => {}} onWantFinished={onWantFinished} onKeepItem={onKeepItem} />
      </NavigationFocusProvider>
    );
    const view = render(element(workingSet()));
    return { view, onWantFinished, onKeepItem, update: (snapshot: WorkGraphPanelData) => view.rerender(element(snapshot)) };
  }
  const drawerTitle = (view: View) =>
    view.queryByTestId("workgraph-graph-detail")?.querySelector(".workgraph-graph__detail-title")?.textContent ?? null;

  it("tells its host which item is open, and when none is", () => {
    const { view, onKeepItem } = mount(workingSet());
    expect(wants(onKeepItem)).toBe(null);
    fireEvent.click(view.getByTestId("workgraph-panel-item:tag"));
    expect(wants(onKeepItem)).toBe("tag");
    fireEvent.click(view.getByTestId("workgraph-panel-item:tag"));
    expect(wants(onKeepItem)).toBe(null);
  });

  it("asks its host to keep a finished item a link names, and for no finished rows", () => {
    const { view, onWantFinished, onKeepItem, update } = follow("notes");
    // The working set does not hold the item: nothing is open yet, the host
    // is told which item is wanted, and no finished row is asked for.
    expect(drawerTitle(view)).toBe(null);
    expect(wants(onKeepItem)).toBe("notes");
    expect(onWantFinished.mock.calls.map((call) => call[0])).toEqual([false]);
    // The host read it by its id and holds it beside the working set.
    update(workingSet({ items: [...LIVE, NOTES] }));
    expect(drawerTitle(view)).toBe("Write the notes");
    // It is among the runtime's counts: nothing is counted twice, and
    // finished items stay hidden.
    expect(scope(view)).toBe("5 open items · 7 finished items hidden (1 failed)");
    expect(text(view, "workgraph-summary")).toContain("12 items");
    expect(view.getByTestId("workgraph-show-finished").getAttribute("aria-pressed")).toBe("false");
    expect(onWantFinished.mock.calls.map((call) => call[0])).toEqual([false]);
    // Closing it ends the keeping.
    fireEvent.click(view.getByRole("button", { name: /close/i }));
    expect(wants(onKeepItem)).toBe(null);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });

  it("keeps the drawer of an item that finished while it was open", () => {
    const { view, onKeepItem, onWantFinished, update } = mount(workingSet());
    fireEvent.click(view.getByTestId("workgraph-panel-item:tag"));
    expect(view.getByTestId("workgraph-drawer").textContent).toContain("Tag the commit");
    // The item was completed: the working set no longer lists it, and the
    // host, which was told to keep it, read it by its id.
    const done = { ...LIVE[3], status: "completed", revision: 2 };
    update(workingSet({
      items: [...LIVE.filter((entry) => entry.id !== "tag"), done],
      edges: LIVE_EDGES.filter((edge) => edge.from_id !== "tag"),
      readyItemIds: ["triage"],
      finishedCounts: { total: 8, failed: 1 },
    }));
    expect(view.getByTestId("workgraph-drawer").textContent).toContain("Tag the commit");
    expect(view.getByTestId("workgraph-drawer").textContent).toContain("Completed");
    // The list no longer shows it, and it is not counted twice.
    expect(view.queryByTestId("workgraph-panel-item:tag")).toBeNull();
    expect(scope(view)).toBe("4 open items · 8 finished items hidden (1 failed)");
    expect(wants(onKeepItem)).toBe("tag");
    expect(onWantFinished.mock.calls.map((call) => call[0])).toEqual([false]);
    fireEvent.click(view.getByRole("button", { name: /close/i }));
    expect(wants(onKeepItem)).toBe(null);
  });

  it("lets go of an item the runtime did not give its host", () => {
    const { view, onKeepItem, update } = follow("gone");
    expect(wants(onKeepItem)).toBe("gone");
    update(workingSet({ unreadableItemIds: ["gone"] }));
    expect(wants(onKeepItem)).toBe(null);
    expect(drawerTitle(view)).toBe(null);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });

  it("takes its wishes with it when it closes", () => {
    const { view, onWantFinished, onKeepItem } = mount(workingSet());
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    fireEvent.click(view.getByTestId("workgraph-panel-item:tag"));
    expect(wants(onWantFinished)).toBe(true);
    expect(wants(onKeepItem)).toBe("tag");
    // Put the page's choices back before the pane goes.
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    onWantFinished.mockClear();
    onKeepItem.mockClear();
    view.unmount();
    expect(onWantFinished.mock.calls.map((call) => call[0])).toEqual([false]);
    expect(onKeepItem.mock.calls.map((call) => call[0])).toEqual([null]);
  });
});

describe("WorkGraph panel, a goal whose finished items were opened", () => {
  it("forgets the goal when the ledger no longer holds it, and stops asking for finished rows", () => {
    const { view, onWantFinished, update } = mount(workingSet());
    fireEvent.click(view.getByTestId("workgraph-goal-finished:ship"));
    expect(wants(onWantFinished)).toBe(true);
    // Another ledger: the goal is not in it, and nothing on screen could
    // close it.
    const other = [item("alpha", 1, { title: "Draft the plan" })];
    update(workingSet({ items: other, edges: [], readyItemIds: ["alpha"], finishedCounts: { total: 0, failed: 0 } }));
    expect(wants(onWantFinished)).toBe(false);
    // The first ledger again: the goal's finished items are not open.
    update(workingSet());
    expect(view.getByTestId("workgraph-goal-finished:ship").getAttribute("aria-expanded")).toBe("false");
    expect(wants(onWantFinished)).toBe(false);
  });
});

describe("WorkGraph panel, an item that waits on an item the panel does not hold", () => {
  const rowText = (view: View, id: string) => text(view, `workgraph-panel-item:${id}`);

  it("says so for an open item the runtime does not call ready, and for no other", () => {
    // The runtime calls "triage" ready and not "tag": nothing held here
    // says why (no blocker among the items, no child, no time window).
    const { view } = mount(workingSet({ readyItemIds: ["triage"] }));
    expect(rowText(view, "tag")).toContain("Waits on an item that is not shown");
    expect(rowText(view, "triage")).not.toContain("Waits on");
    // In progress: it does not wait. Blocked by an item that is held: named.
    expect(rowText(view, "build")).not.toContain("Waits on");
    expect(rowText(view, "sign")).toContain("Blocked by Build the binaries");
    expect(rowText(view, "sign")).not.toContain("Waits on");
    // The drawer says so too, and names the likely cause while finished
    // items are hidden without asserting it: a blocker the person is not
    // shown brings the same state.
    fireEvent.click(view.getByTestId("workgraph-panel-item:tag"));
    const waits = text(view, "workgraph-drawer:waits-unseen");
    expect(waits).toContain("An item that is not shown here.");
    expect(waits).toContain("Most often one that failed or was cancelled: it still holds this item back and is hidden with the finished items.");
  });

  it("names no likely cause when the read did not reach every open item", () => {
    // More items are open than one read returns: the item it waits on may
    // as well be an open one beyond the cut.
    const { view } = mount(workingSet({ readyItemIds: ["triage"], truncated: true, liveComplete: false, liveTotal: 1200 }));
    expect(rowText(view, "tag")).toContain("Waits on an item that is not shown");
    fireEvent.click(view.getByTestId("workgraph-panel-item:tag"));
    const waits = text(view, "workgraph-drawer:waits-unseen");
    expect(waits).toContain("An item that is not shown here.");
    expect(waits).not.toContain("Most often");
  });

  it("says nothing of the kind on a blocker count the item stores", () => {
    // The count an item stores is what the runtime counted when it last
    // checked that item, not what holds now.
    const items = [
      ...LIVE,
      item("counted", 29, { title: "Send the invoice", machine_state: { unresolved_blocker_count: 1 } }),
      item("held-back", 30, { title: "Publish the report", status: "blocked", machine_state: { unresolved_blocker_count: 1 } }),
      item("on-hold", 31, { title: "Order the hardware", status: "blocked" }),
      item("under-way", 32, { title: "Draft the summary", status: "in_progress", machine_state: { unresolved_blocker_count: 1 } }),
    ];
    // The runtime calls "counted" ready: it can start, whatever it stores.
    const { view } = mount(workingSet({ items, readyItemIds: ["tag", "triage", "counted"] }));
    expect(rowText(view, "counted")).not.toContain("Waits on");
    // The ready items say nothing of a blocked item or one in progress.
    expect(rowText(view, "held-back")).not.toContain("Waits on");
    expect(rowText(view, "on-hold")).not.toContain("Waits on");
    expect(rowText(view, "under-way")).not.toContain("Waits on");
  });

  it("judges an item's time window at the time of the read, not at the browser's clock", () => {
    // The read is of 12:00. "embargoed" may not start before 12:00:30, a
    // time the browser's clock is long past: the runtime left it out of the
    // ready items for that, and the panel holds the reason.
    const items = [
      ...LIVE,
      item("embargoed", 40, { title: "Announce the release", not_before: "2026-11-18T12:00:30Z" }),
      item("unexplained", 41, { title: "Archive the branch" }),
    ];
    const { view } = mount(workingSet({ items, capturedAt: "2026-11-18T12:00:00Z" }));
    expect(rowText(view, "embargoed")).not.toContain("Waits on");
    expect(rowText(view, "unexplained")).toContain("Waits on an item that is not shown");
  });

  it("names the blocker instead once finished items are held", () => {
    const failed = item("broken", 5, { title: "Rebuild the index", status: "failed" });
    const { view } = mount(workingSet({
      items: [...LIVE, failed],
      edges: [...LIVE_EDGES, { kind: "blocks", from_id: "broken", to_id: "tag" }],
      readyItemIds: ["triage"],
      finishedHeld: true,
      finishedCounts: null,
    }));
    expect(rowText(view, "tag")).toContain("Blocked by Rebuild the index");
    expect(rowText(view, "tag")).not.toContain("Waits on");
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

  it("keeps the previous page and marks it stale on a failed refresh", () => {
    const events = Array.from({ length: 60 }, (_, i) => event(60 - i, i % 2 ? "tag" : "build"));
    const activity = { state: "read", cut: false, readAt: Date.now() } as const;
    const { view, update } = mount(workingSet({ events, activity }));
    const rows = () => view.getByTestId("workgraph-activity").querySelectorAll(".workgraph-event");
    expect(rows()).toHaveLength(20);
    fireEvent.change(view.getByLabelText("Search work events"), { target: { value: "commit" } });
    fireEvent.click(view.getByLabelText("Next work events"));
    expect(rows()).toHaveLength(10);
    expect(rows()[0].getAttribute("data-seq")).toBe("19");
    update(workingSet({ events, activity: { ...activity, state: "failed" } }));
    expect(view.container.textContent).toContain("Refresh failed");
    expect(rows()[0].getAttribute("data-seq")).toBe("19");
    fireEvent.click(rows()[0]);
    const drawer = view.getByTestId("workgraph-drawer");
    expect(drawer.textContent).toContain("Refresh failed");
    fireEvent.click(view.getByText("Show all 30"));
    fireEvent.change(view.getByLabelText("Search item events"), { target: { value: "absent" } });
    expect(drawer.textContent).toContain("No matching activity");
    fireEvent.click(view.getByText("Show fewer"));
    expect(drawer.querySelectorAll(".workgraph-event")).toHaveLength(5);
    update(workingSet({ events, activity }));
    expect(view.container.textContent).not.toContain("Refresh failed");
  });

  it("never says no activity for a read that was cut", () => {
    const { view } = mount(workingSet({ activity: { state: "read", cut: true, readAt: Date.now() } }));
    expect(view.container.textContent).toContain("Activity was not read in full.");
    expect(view.container.textContent).not.toContain("No activity yet");
  });

  it("says no activity yet only for a whole read from the start of the ledger that gave none", () => {
    const { view } = mount(workingSet({ activity: { state: "read", cut: false, readAt: Date.now(), fromStart: true } }));
    expect(view.container.textContent).toContain("No activity yet");
  });

  it("says that the recent window holds none for a read that began behind the newest event", () => {
    // The ledger's mark also counts events that are not shown: an empty
    // window is not an empty ledger.
    const { view } = mount(workingSet({ activity: { state: "read", cut: false, readAt: Date.now(), fromStart: false } }));
    expect(view.container.textContent).toContain("No activity in the recent window.");
    expect(view.container.textContent).not.toContain("No activity yet");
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
