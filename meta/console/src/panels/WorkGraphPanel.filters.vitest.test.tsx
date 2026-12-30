import React from "react";
import { act, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { WorkGraphWireEdge, WorkGraphWireItem } from "../types";
import { NavigationFocusProvider } from "../lib/navigation-focus";
import { WorkGraphPanel, __workGraphPanelTest } from "./WorkGraphPanel";
import type { WorkGraphPanelData } from "./WorkGraphPanel";

// The rendered panel: finished items hidden by default in the Outline and in
// the Graph, the hidden counts, each filter, and the list a person reads.

function item(id: string, minute: number, overrides: Partial<WorkGraphWireItem> = {}): WorkGraphWireItem {
  const at = new Date(Date.parse("2026-11-18T09:00:00Z") + minute * 60_000).toISOString();
  return { id, title: id, status: "open", revision: 1, created_at: at, updated_at: at, ...overrides };
}
const owner = (id: string, name: string) => ({ key: { kind: "agent", id }, display_name: name });
const parent = (child: string, of: string): WorkGraphWireEdge => ({ kind: "parent", from_id: child, to_id: of });

const ITEMS: WorkGraphWireItem[] = [
  item("archive", 0, { title: "Archive the old site", status: "completed" }),
  item("export", 1, { title: "Export the pages", status: "completed" }),
  item("delete", 2, { title: "Delete the bucket", status: "completed" }),
  item("ship", 10, { title: "Ship the release", status: "in_progress", owner: owner("planner", "Planner") }),
  item("build", 11, { title: "Build the binaries", status: "in_progress", owner: owner("builder", "Builder"), labels: ["release"] }),
  item("notes", 12, { title: "Write the notes", status: "completed", labels: ["docs"] }),
  item("sign", 13, { title: "Sign the binaries", status: "blocked", labels: ["release"], description: "Needs the hardware key." }),
  item("tag", 14, { title: "Tag the commit", labels: ["release"] }),
  item("old-fix", 15, { title: "Backport the fix", status: "cancelled" }),
  item("triage", 20, { title: "Triage the inbox", owner: owner("planner", "Planner"), labels: ["bug"] }),
  item("typo", 21, { title: "Fix the typo", status: "completed" }),
  item("broken", 22, { title: "Rebuild the index", status: "failed" }),
];
const EDGES: WorkGraphWireEdge[] = [
  parent("export", "archive"),
  parent("delete", "archive"),
  parent("build", "ship"),
  parent("notes", "ship"),
  parent("sign", "ship"),
  parent("tag", "ship"),
  parent("old-fix", "ship"),
  { kind: "blocks", from_id: "build", to_id: "sign" },
];

function data(overrides: Partial<WorkGraphPanelData> = {}): WorkGraphPanelData {
  return {
    items: ITEMS,
    edges: EDGES,
    attention: [],
    events: [],
    capturedAt: "2026-11-18T12:00:00Z",
    readyItemIds: ["tag", "triage"],
    unavailable: false,
    denied: false,
    error: null,
    ...overrides,
  };
}

function panel(snapshot: WorkGraphPanelData = data()) {
  return render(<WorkGraphPanel data={snapshot} canManage={false} onRefresh={() => {}} />);
}

type View = ReturnType<typeof panel>;

/// The item ids of the outline's rows and goal cards, in the order drawn.
function outlineIds(view: View): string[] {
  return Array.from(view.container.querySelectorAll('[data-testid^="workgraph-panel-item:"]'))
    .map((element) => element.getAttribute("data-testid")!.slice("workgraph-panel-item:".length));
}

function graphIds(view: View): string[] {
  return Array.from(view.container.querySelectorAll('[data-testid="workgraph-graph-node"]'))
    .map((element) => element.getAttribute("data-item-id")!)
    .sort();
}

const scope = (view: View) => view.getByTestId("workgraph-scope").textContent ?? "";
const pressed = (view: View, id: string) => view.queryByTestId(id)?.getAttribute("aria-pressed") === "true";

/// Puts every filter back to its default: the panel keeps them for the page.
function rest(view: View) {
  const clear = view.queryByTestId("workgraph-filters-clear");
  if (clear) fireEvent.click(clear);
  if (pressed(view, "workgraph-show-finished")) fireEvent.click(view.getByTestId("workgraph-show-finished"));
}

/// Ticks or unticks one entry of the holder or label menu, and closes the menu.
function choose(view: View, menu: "holder" | "label" | "priority", id: string) {
  const trigger = () => view.getByTestId(`workgraph-filter-${menu}`);
  if (trigger().getAttribute("aria-expanded") !== "true") fireEvent.click(trigger());
  fireEvent.click(view.getByTestId(`workgraph-filter-${menu}:${id}`));
  if (trigger().getAttribute("aria-expanded") === "true") fireEvent.click(trigger());
}

beforeEach(() => {
  window.localStorage.clear();
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
});
afterEach(() => vi.restoreAllMocks());

describe("WorkGraph panel default", () => {
  it("shows open work in the Outline and hides finished items, with the hidden counts by status", () => {
    const view = panel();
    rest(view);
    expect(outlineIds(view)).toEqual(["ship", "build", "sign", "tag", "triage"]);
    expect(scope(view)).toBe("5 open items · 7 finished items hidden (5 completed, 1 cancelled, 1 failed)");
    expect(pressed(view, "workgraph-show-finished")).toBe(false);
    expect(view.getByTestId("workgraph-show-finished").textContent).toBe("Show finished");
  });

  it("draws the same items in the Graph: no finished item, no finished goal", () => {
    const view = panel();
    rest(view);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    expect(graphIds(view)).toEqual(["build", "ship", "sign", "tag", "triage"]);
    expect(scope(view)).toBe("5 open items · 7 finished items hidden (5 completed, 1 cancelled, 1 failed)");
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });

  it("shows finished items when asked, active goals first, and keeps the choice for the page", () => {
    const view = panel();
    rest(view);
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    expect(pressed(view, "workgraph-show-finished")).toBe(true);
    expect(view.getByTestId("workgraph-show-finished").textContent).toBe("Hide finished");
    expect(scope(view)).toBe("12 items, finished ones included");
    // The finished goal is folded to its card, after the goal in progress.
    expect(outlineIds(view)).toEqual(["ship", "build", "sign", "tag", "notes", "old-fix", "archive", "triage", "broken", "typo"]);
    // Its own items open in place.
    fireEvent.click(view.getByTestId("workgraph-goal-finished:archive"));
    expect(outlineIds(view)).toEqual(["ship", "build", "sign", "tag", "notes", "old-fix", "archive", "export", "delete", "triage", "broken", "typo"]);
    fireEvent.click(view.getByTestId("workgraph-goal-finished:archive"));

    // The Graph draws them too.
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    expect(graphIds(view).includes("notes")).toBe(true);
    expect(graphIds(view).includes("archive")).toBe(true);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));

    // A panel mounted again (the dock rebuilds panels) opens the same way.
    view.unmount();
    const again = panel();
    expect(pressed(again, "workgraph-show-finished")).toBe(true);
    expect(outlineIds(again).includes("notes")).toBe(true);
    rest(again);
    expect(outlineIds(again)).toEqual(["ship", "build", "sign", "tag", "triage"]);
  });

  it("opens one goal's finished items in place while the rest stay hidden", () => {
    const view = panel();
    rest(view);
    const toggle = view.getByTestId("workgraph-goal-finished:ship");
    expect(toggle.textContent).toBe("Show 2 finished items");
    fireEvent.click(toggle);
    expect(outlineIds(view)).toEqual(["ship", "build", "sign", "tag", "notes", "old-fix", "triage"]);
    expect(view.getByTestId("workgraph-goal-finished:ship").textContent).toBe("Hide finished items");
    fireEvent.click(view.getByTestId("workgraph-goal-finished:ship"));
    expect(outlineIds(view)).toEqual(["ship", "build", "sign", "tag", "triage"]);
  });

  it("lists the agents of a hidden finished goal with the goal, not apart from it", () => {
    const binding = (id: string, itemId: string) => ({
      binding_id: id,
      work_ref: { item_id: itemId },
      mode: "pursue",
      status: { state: "active" },
    });
    const view = panel(data({
      attention: [binding("bind-archive", "archive"), binding("bind-ship", "ship"), binding("bind-elsewhere", "not-read")],
    }));
    rest(view);
    const bindings = () => Array.from(view.container.querySelectorAll('[data-testid^="workgraph-panel-binding:"]'))
      .map((element) => element.getAttribute("data-testid")!.slice("workgraph-panel-binding:".length))
      .sort();
    // The open goal's agent on its card, and the agent of a goal the read
    // did not return; the finished goal's agent waits with its goal.
    expect(bindings()).toEqual(["bind-elsewhere", "bind-ship"]);
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    expect(bindings()).toEqual(["bind-archive", "bind-elsewhere", "bind-ship"]);
    rest(view);
  });

  it("says so when every item is finished, and offers to show them", () => {
    const view = panel(data({
      items: [item("done-1", 0, { status: "completed" }), item("done-2", 1, { status: "cancelled" })],
      edges: [],
      readyItemIds: [],
    }));
    rest(view);
    expect(outlineIds(view)).toEqual([]);
    const empty = view.getByTestId("workgraph-nothing-shown");
    expect(empty.textContent?.includes("No open work")).toBe(true);
    fireEvent.click(within(empty).getByRole("button"));
    expect(outlineIds(view)).toEqual(["done-1", "done-2"]);
    rest(view);
  });

  it("draws the finished items under no goal in the Graph once finished items are shown, also when every one of them is finished", () => {
    // The one open item under no goal is completed here: every item under no
    // goal is finished.
    const view = panel(data({
      items: ITEMS.map((entry) => (entry.id === "triage" ? { ...entry, status: "completed" } : entry)),
      readyItemIds: ["tag"],
    }));
    rest(view);
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    const underNoGoal = ["triage", "typo", "broken"];
    // The Outline lists them, one row each.
    expect(underNoGoal.filter((id) => outlineIds(view).includes(id))).toEqual(underNoGoal);
    // The Graph draws them too: they are not a goal that could be opened.
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    expect(underNoGoal.filter((id) => graphIds(view).includes(id))).toEqual(underNoGoal);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
    rest(view);
  });
});

describe("WorkGraph panel filters", () => {
  it("narrows by status with a count on every chip, in the Outline and in the Graph", () => {
    const view = panel();
    rest(view);
    expect(view.getByTestId("workgraph-filter:in_progress").textContent).toBe("In progress2");
    expect(view.getByTestId("workgraph-filter:blocked").textContent).toBe("Blocked1");
    expect(view.getByTestId("workgraph-filter:ready").textContent).toBe("Ready2");
    // The finished statuses are offered once finished items are shown.
    expect(view.queryByTestId("workgraph-filter:completed")).toBeNull();

    fireEvent.click(view.getByTestId("workgraph-filter:blocked"));
    expect(pressed(view, "workgraph-filter:blocked")).toBe(true);
    // The goal stays as context for its blocked item.
    expect(outlineIds(view)).toEqual(["ship", "sign"]);
    expect(view.getByTestId("workgraph-panel-item:ship").getAttribute("data-context")).toBe("true");
    expect(view.getByTestId("workgraph-panel-item:sign").getAttribute("data-context")).toBeNull();
    expect(scope(view)).toBe("Showing 1 of 5 open items · 7 finished items hidden (5 completed, 1 cancelled, 1 failed)");

    fireEvent.click(view.getByTestId("workgraph-filter:ready"));
    expect(outlineIds(view)).toEqual(["ship", "sign", "tag", "triage"]);

    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    expect(graphIds(view)).toEqual(["ship", "sign", "tag", "triage"]);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));

    fireEvent.click(view.getByTestId("workgraph-filters-clear"));
    expect(outlineIds(view)).toEqual(["ship", "build", "sign", "tag", "triage"]);
    expect(view.queryByTestId("workgraph-filters-clear")).toBeNull();
  });

  it("offers the finished statuses once finished items are shown", () => {
    const view = panel();
    rest(view);
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    expect(view.getByTestId("workgraph-filter:completed").textContent).toBe("Completed5");
    expect(view.getByTestId("workgraph-filter:cancelled").textContent).toBe("Cancelled1");
    expect(view.getByTestId("workgraph-filter:failed").textContent).toBe("Failed1");
    fireEvent.click(view.getByTestId("workgraph-filter:failed"));
    expect(outlineIds(view)).toEqual(["broken"]);
    // Hiding finished items again drops the finished status with them.
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    expect(outlineIds(view)).toEqual(["ship", "build", "sign", "tag", "triage"]);
    rest(view);
  });

  it("lists a filter's matches that lie under a finished goal, in the Outline and in the Graph, as many as the count says", () => {
    // The finished goal holds a completed, a cancelled and a failed item.
    const view = panel(data({
      items: [
        ...ITEMS,
        item("mirror", 3, { title: "Mirror the old site", status: "cancelled" }),
        item("purge", 4, { title: "Purge the cache", status: "failed" }),
      ],
      edges: [...EDGES, parent("mirror", "archive"), parent("purge", "archive")],
    }));
    rest(view);
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    // Nothing narrows the list: the finished goal is folded to its card.
    expect(outlineIds(view).includes("export")).toBe(false);

    /// The items a view lists that are not there as context only.
    const matchesListed = (testIds: string, quiet: (element: Element) => boolean) =>
      Array.from(view.container.querySelectorAll(testIds)).filter((element) => !quiet(element)).length;
    /// Both views hold exactly these items, and as many matches as the
    /// count line says.
    const both = (expected: string[], count: string, matches: number) => {
      expect(scope(view)).toBe(count);
      expect([...outlineIds(view)].sort()).toEqual([...expected].sort());
      expect(matchesListed('[data-testid^="workgraph-panel-item:"]', (row) => row.getAttribute("data-context") === "true")).toBe(matches);
      fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
      expect(graphIds(view)).toEqual([...expected].sort());
      expect(matchesListed('[data-testid="workgraph-graph-node"]', (card) => card.classList.contains("is-dim"))).toBe(matches);
      fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
    };

    // By text: the match, under its goal.
    const search = view.getByTestId("workgraph-search") as HTMLInputElement;
    fireEvent.change(search, { target: { value: "Export the pages" } });
    both(["archive", "export"], "Showing 1 of 14 items, finished ones included", 1);
    fireEvent.change(search, { target: { value: "" } });

    // By each finished status: the matches under the finished goal with the
    // ones elsewhere.
    fireEvent.click(view.getByTestId("workgraph-filter:completed"));
    both(["ship", "notes", "archive", "export", "delete", "typo"], "Showing 5 of 14 items, finished ones included", 5);
    fireEvent.click(view.getByTestId("workgraph-filter:completed"));
    fireEvent.click(view.getByTestId("workgraph-filter:cancelled"));
    both(["ship", "old-fix", "archive", "mirror"], "Showing 2 of 14 items, finished ones included", 2);
    fireEvent.click(view.getByTestId("workgraph-filter:cancelled"));
    fireEvent.click(view.getByTestId("workgraph-filter:failed"));
    both(["archive", "purge", "broken"], "Showing 2 of 14 items, finished ones included", 2);
    fireEvent.click(view.getByTestId("workgraph-filter:failed"));

    // With no filter left the finished goal is folded again.
    expect(outlineIds(view).includes("export")).toBe(false);
    rest(view);
  });

  it("narrows by holder, by name, with Unassigned as a choice", () => {
    const view = panel();
    rest(view);
    choose(view, "holder", "agent:planner");
    expect(outlineIds(view)).toEqual(["ship", "triage"]);
    expect(view.getByTestId("workgraph-filter-holder").textContent?.includes("Planner")).toBe(true);
    // The key never shows; the name does.
    expect(view.getByTestId("workgraph-filter-holder").textContent?.includes("agent:")).toBe(false);
    choose(view, "holder", "agent:planner");
    choose(view, "holder", "unassigned");
    expect(outlineIds(view)).toEqual(["ship", "sign", "tag"]);
    expect(view.getByTestId("workgraph-panel-item:ship").getAttribute("data-context")).toBe("true");
    rest(view);
  });

  it("narrows by label", () => {
    const view = panel();
    rest(view);
    choose(view, "label", "release");
    expect(outlineIds(view)).toEqual(["ship", "build", "sign", "tag"]);
    expect(view.getByTestId("workgraph-filter-label").textContent?.includes("release")).toBe(true);
    expect(scope(view).startsWith("Showing 3 of 5 open items")).toBe(true);
    rest(view);
  });

  it("narrows by text, and says so when nothing matches", () => {
    const view = panel();
    rest(view);
    const search = view.getByTestId("workgraph-search") as HTMLInputElement;
    fireEvent.change(search, { target: { value: "binaries" } });
    expect(outlineIds(view)).toEqual(["ship", "build", "sign"]);
    fireEvent.change(search, { target: { value: "no such thing" } });
    expect(outlineIds(view)).toEqual([]);
    const empty = view.getByTestId("workgraph-nothing-shown");
    expect(empty.textContent?.includes("No work items match")).toBe(true);
    fireEvent.click(within(empty).getByRole("button"));
    expect(outlineIds(view)).toEqual(["ship", "build", "sign", "tag", "triage"]);
  });

  it("leaves the figures alone: they count the ledger, not the filter", () => {
    const view = panel();
    rest(view);
    const done = () => view.getByTestId("workgraph-glance:done").querySelector(".cc-figure__value")?.textContent?.trim();
    expect(done()).toBe("5");
    fireEvent.click(view.getByTestId("workgraph-filter:blocked"));
    expect(done()).toBe("5");
    rest(view);
  });
});

describe("WorkGraph panel list", () => {
  it("reads each row as title, what it waits on, who holds it, its status and its age", () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date("2026-11-20T12:00:00Z"));
    try {
      const view = panel();
      rest(view);
      const row = (id: string) => view.getByTestId(`workgraph-panel-item:${id}`);
      expect(row("sign").querySelector(".cc-row__title")?.textContent).toBe("Sign the binaries");
      expect(row("sign").querySelector(".cc-row__sub")?.textContent).toBe("Blocked by Build the binaries");
      expect(row("sign").querySelector(".workgraph-row__status")?.textContent).toBe("Blocked");
      expect(row("sign").querySelector(".workgraph-row__owner")?.textContent).toBe("Unassigned");
      // The holder by name (its avatar carries the initial beside it).
      expect(row("build").querySelector(".workgraph-row__owner .cc-agent__name")?.textContent).toBe("Builder");
      // Created two days ago.
      expect(row("build").querySelector(".workgraph-row__age")?.textContent).toBe("2d");
      // Ids are never the row's text.
      expect(row("build").textContent?.includes("build")).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("WorkGraph panel outline drawer", () => {
  it("opens an item's drawer from its row and a goal's from its title, beside the list", () => {
    const view = panel();
    rest(view);
    fireEvent.click(view.getByTestId("workgraph-panel-item:sign"));
    const title = () => view.getByTestId("workgraph-graph-detail").querySelector(".workgraph-graph__detail-title")?.textContent;
    expect(title()).toBe("Sign the binaries");
    expect(view.getByTestId("workgraph-drawer:blocked-by").textContent?.includes("Build the binaries")).toBe(true);
    // The Outline stays the view, with its rows.
    expect(pressed(view, "workgraph-view-toggle:tree")).toBe(true);
    expect(outlineIds(view)).toEqual(["ship", "build", "sign", "tag", "triage"]);
    // A link in the drawer opens the linked item.
    const blocker = Array.from(view.getByTestId("workgraph-drawer:blocked-by").querySelectorAll("button"))
      .find((button) => button.textContent === "Build the binaries")!;
    fireEvent.click(blocker);
    expect(title()).toBe("Build the binaries");
    // A goal's title opens the goal; the same title again closes it.
    fireEvent.click(view.getByTestId("workgraph-goal-open:ship"));
    expect(title()).toBe("Ship the release");
    fireEvent.click(view.getByTestId("workgraph-goal-open:ship"));
    expect(view.queryByTestId("workgraph-graph-detail")).toBeNull();
  });

  it("leads from an item's drawer to its dependencies in the Graph", () => {
    const view = panel();
    rest(view);
    fireEvent.click(view.getByTestId("workgraph-panel-item:sign"));
    fireEvent.click(view.getByTestId("workgraph-focus-item"));
    expect(pressed(view, "workgraph-view-toggle:graph")).toBe(true);
    expect(view.getByTestId("workgraph-focus").textContent?.includes("Sign the binaries")).toBe(true);
    expect(graphIds(view)).toEqual(["build", "sign"]);
    fireEvent.click(view.getByTestId("workgraph-focus-exit"));
    expect(view.queryByTestId("workgraph-focus")).toBeNull();
    // The panel remembers its view between mounts: leave it in the Outline.
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });
});

describe("WorkGraph panel, the drawer when an item's dependencies open", () => {
  // Each row starts as a page that was just opened does, whatever the row
  // before it left.
  beforeEach(() => __workGraphPanelTest.resetPageMemory());

  /// The two boxes of the kit's drawer layout, where a browser puts them: a
  /// unit environment lays nothing out. With `pane`, the panel's measure is
  /// as wide as the pane and the Graph's canvas as wide as the main view, so
  /// the Graph has a size to fit its picture into.
  function lay(drawer: { left: number; width: number }, main: { left: number; width: number }, pane?: number) {
    const rect = ({ left, width }: { left: number; width: number }) =>
      ({ left, right: left + width, top: 0, bottom: 480, width, height: width ? 480 : 0, x: left, y: 0, toJSON: () => ({}) }) as DOMRect;
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      if (this.classList.contains("cc-drawer-layout__drawer")) return rect(drawer);
      if (this.classList.contains("cc-drawer-layout__main")) return rect(main);
      if (pane !== undefined && this.classList.contains("workgraph__measure")) return rect({ left: 0, width: pane });
      if (pane !== undefined && this.getAttribute("aria-roledescription") === "graph") return rect({ left: 0, width: main.width });
      return rect({ left: 0, width: 0 });
    });
  }
  const drawerOpen = (view: View) => view.queryByTestId("workgraph-graph-detail") !== null;

  it("closes the drawer where it lies over the picture, from the Graph and from the Outline", () => {
    const view = panel();
    rest(view);
    // A pane of 860 px: the drawer lies over the right 340 px.
    lay({ left: 520, width: 340 }, { left: 0, width: 860 });

    // From the Outline's drawer.
    fireEvent.click(view.getByTestId("workgraph-panel-item:sign"));
    expect(drawerOpen(view)).toBe(true);
    fireEvent.click(view.getByTestId("workgraph-focus-item"));
    expect(pressed(view, "workgraph-view-toggle:graph")).toBe(true);
    expect(view.getByTestId("workgraph-focus").textContent?.includes("Sign the binaries")).toBe(true);
    expect(graphIds(view)).toEqual(["build", "sign"]);
    // The dependencies are a picture: the drawer gave way to it.
    expect(drawerOpen(view)).toBe(false);

    // From the Graph's own drawer the same holds: the item is opened in the
    // Outline and the view changed to the Graph, which keeps it open.
    fireEvent.click(view.getByTestId("workgraph-focus-exit"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
    fireEvent.click(view.getByTestId("workgraph-panel-item:sign"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    expect(drawerOpen(view)).toBe(true);
    fireEvent.click(view.getByTestId("workgraph-focus-item"));
    expect(view.getByTestId("workgraph-focus").textContent?.includes("Sign the binaries")).toBe(true);
    expect(drawerOpen(view)).toBe(false);
    fireEvent.click(view.getByTestId("workgraph-focus-exit"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });

  it("closes the drawer where it has taken the picture's place", () => {
    const view = panel();
    rest(view);
    // A pane of 560 px: the drawer is as wide as the pane. The main view is
    // hidden under it and keeps its box.
    lay({ left: 0, width: 560 }, { left: 0, width: 560 });
    fireEvent.click(view.getByTestId("workgraph-panel-item:sign"));
    fireEvent.click(view.getByTestId("workgraph-focus-item"));
    expect(view.getByTestId("workgraph-focus").textContent?.includes("Sign the binaries")).toBe(true);
    expect(drawerOpen(view)).toBe(false);
    fireEvent.click(view.getByTestId("workgraph-focus-exit"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });

  it("keeps the drawer where it sits beside the picture", () => {
    const view = panel();
    rest(view);
    // A pane of 1,020 px: the picture ends where the drawer begins.
    lay({ left: 680, width: 340 }, { left: 0, width: 680 });
    fireEvent.click(view.getByTestId("workgraph-panel-item:sign"));
    fireEvent.click(view.getByTestId("workgraph-focus-item"));
    expect(view.getByTestId("workgraph-focus").textContent?.includes("Sign the binaries")).toBe(true);
    expect(drawerOpen(view)).toBe(true);
    fireEvent.click(view.getByTestId("workgraph-focus-exit"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });

  /// Where the Graph has put its picture: the move and the scale.
  const fit = (view: View) => view.container.querySelector(".cc-viz-world")?.getAttribute("transform") ?? "no picture";
  /// The frames over which the Graph fits, or moves, a picture it has just
  /// drawn.
  const frames = () => act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 120));
  });

  it("opens the picture at the same fit from the Graph's drawer and from the Outline's", async () => {
    // A pane of 700 px, where a panel starts in the Outline. "sign" waits on
    // "build" and blocks "tag", which blocks "triage": four cards in a row,
    // wider than the canvas at the scale the ordinary fit stops at.
    lay({ left: 360, width: 340 }, { left: 0, width: 700 }, 700);
    const view = panel(data({
      edges: [...EDGES, { kind: "blocks", from_id: "sign", to_id: "tag" }, { kind: "blocks", from_id: "tag", to_id: "triage" }],
    }));
    rest(view);
    const scale = (transform: string) => Number(/scale\(([0-9.]+)\)/.exec(transform)?.[1] ?? Number.NaN);

    // From the Graph's own drawer.
    fireEvent.click(view.getByTestId("workgraph-panel-item:sign"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    fireEvent.click(view.getByTestId("workgraph-focus-item"));
    await frames();
    expect(graphIds(view)).toEqual(["build", "sign", "tag", "triage"]);
    const fromGraph = fit(view);
    // The selected step is readable even when the four cards would not fit.
    expect(scale(fromGraph)).toBe(0.85);
    const x = Number(/translate\(([-.0-9]+)/.exec(
      view.container.querySelector('[data-item-id="sign"][data-testid="workgraph-graph-node"]')!.getAttribute("transform")!,
    )?.[1]);
    const center = x * scale(fromGraph) + Number(/translate\(([-.0-9]+)/.exec(fromGraph)?.[1]);
    expect(center).toBeGreaterThan(0);
    expect(center).toBeLessThan(700);
    fireEvent.click(view.getByTestId("workgraph-focus-exit"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));

    // From the Outline's drawer, which builds the Graph on the picture.
    fireEvent.click(view.getByTestId("workgraph-panel-item:sign"));
    fireEvent.click(view.getByTestId("workgraph-focus-item"));
    await frames();
    expect(graphIds(view)).toEqual(["build", "sign", "tag", "triage"]);
    expect(fit(view)).toBe(fromGraph);
    fireEvent.click(view.getByTestId("workgraph-focus-exit"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });

  /// The item whose card holds the keyboard focus, if a card does.
  const focusedCard = () => document.activeElement?.closest("[data-item-id]")?.getAttribute("data-item-id") ?? null;

  it("brings the item the picture was of back into view, with the keyboard focus, on the way back to all work", async () => {
    // Fourteen pairs, each a row of the Graph: "first13" blocks "then13" and
    // lies at the left of the last row, below what the canvas shows of the
    // picture's start. In its own picture it is the first card, at the top.
    const pairs = Array.from({ length: 14 }, (_, index) => [
      item(`first${index}`, 30 + 2 * index, { title: `Prepare lot ${index}` }),
      item(`then${index}`, 31 + 2 * index, { title: `Ship lot ${index}` }),
    ]);
    const ledger = data({
      items: [...ITEMS, ...pairs.flat()],
      edges: [
        ...EDGES,
        ...pairs.map(([first, then]): WorkGraphWireEdge => ({ kind: "blocks", from_id: first.id, to_id: then.id })),
      ],
    });
    const numbers = (transform: string | null | undefined) => (transform?.match(/-?[0-9.]+/g) ?? []).map(Number);
    /// Whether the item's card lies on a canvas of 860 by 480 px, by where
    /// the Graph has put the picture and the card in it.
    const onCanvas = (view: View, id: string) => {
      const [moveX, moveY, zoom] = numbers(fit(view));
      const card = view.container.querySelector(`[data-testid="workgraph-graph-node"][data-item-id="${id}"]`);
      const [x, y] = numbers(card?.getAttribute("transform"));
      const left = x * zoom + moveX;
      const top = y * zoom + moveY;
      return left >= 0 && left <= 860 && top >= 0 && top <= 480;
    };
    /// The time the Graph takes to move its cards to a new picture's places.
    const settled = () => act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 520));
    });
    /// From the item's drawer to its dependencies and back, with the focus
    /// on each button as it is pressed. Answers where the Graph then is.
    const thereAndBack = async (view: View) => {
      // A pane this wide starts in the Graph: the item is opened in the
      // Outline, where a row can be asked for by its id.
      fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
      fireEvent.click(view.getByTestId("workgraph-panel-item:first13"));
      fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
      await settled();
      act(() => view.getByTestId("workgraph-focus-item").focus());
      fireEvent.click(view.getByTestId("workgraph-focus-item"));
      await settled();
      expect(graphIds(view)).toEqual(["first13", "then13"]);
      act(() => view.getByTestId("workgraph-focus-exit").focus());
      fireEvent.click(view.getByTestId("workgraph-focus-exit"));
      await settled();
      return fit(view);
    };

    // A pane of 860 px: the drawer gave way to the picture, so no item is
    // open on the way back.
    lay({ left: 520, width: 340 }, { left: 0, width: 860 }, 860);
    const narrow = panel(ledger);
    rest(narrow);
    fireEvent.click(narrow.getByTestId("workgraph-show-diagram"));
    // The diagram begins at the start of the picture: the
    // item's card is not on the canvas there.
    await settled();
    expect(onCanvas(narrow, "first13")).toBe(false);
    await thereAndBack(narrow);
    expect(drawerOpen(narrow)).toBe(false);
    // The Graph moved to the item, and the item's card has the focus.
    expect({ onCanvas: onCanvas(narrow, "first13"), focus: focusedCard() }).toEqual({ onCanvas: true, focus: "first13" });
    fireEvent.click(narrow.getByTestId("workgraph-view-toggle:tree"));
    narrow.unmount();

    // A pane where the drawer sits beside the picture: the drawer stays, so
    // the item is open on the way back. Its card is on the canvas and has
    // the focus here too.
    __workGraphPanelTest.resetPageMemory();
    vi.restoreAllMocks();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
    lay({ left: 860, width: 340 }, { left: 0, width: 860 }, 1200);
    const wide = panel(ledger);
    rest(wide);
    await thereAndBack(wide);
    expect(drawerOpen(wide)).toBe(true);
    expect({ onCanvas: onCanvas(wide, "first13"), focus: focusedCard() }).toEqual({ onCanvas: true, focus: "first13" });
    fireEvent.click(wide.getByRole("button", { name: "Close details" }));
    fireEvent.click(wide.getByTestId("workgraph-view-toggle:tree"));
    // A limit of its own. The row waits seven times, on real timers, for the
    // Graph to move its cards and its view to a new picture's places (520 ms
    // each, 3.6 s in all) and builds two panels of 34 items: 4.1 to 4.8 s as
    // measured, and 5.2 s on a slow runner, against the suite's 5 s.
  }, 15_000);

  it("hands the keyboard focus to the item's card when the drawer that held it gives way", async () => {
    const view = panel();
    rest(view);
    lay({ left: 520, width: 340 }, { left: 0, width: 860 });

    // From the Graph's own drawer: the button that is pressed holds the focus.
    fireEvent.click(view.getByTestId("workgraph-panel-item:sign"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    view.getByTestId("workgraph-focus-item").focus();
    expect(document.activeElement).toBe(view.getByTestId("workgraph-focus-item"));
    fireEvent.click(view.getByTestId("workgraph-focus-item"));
    expect(drawerOpen(view)).toBe(false);
    // The button went with the drawer. The item's card has the focus, as
    // when a drawer is closed: Enter opens the drawer again, and the picture
    // stays.
    expect(focusedCard()).toBe("sign");
    fireEvent.keyDown(document.activeElement as Element, { key: "Enter" });
    expect(drawerOpen(view)).toBe(true);
    expect(view.queryByTestId("workgraph-focus")).not.toBeNull();
    fireEvent.click(view.getByRole("button", { name: "Close details" }));

    // From the Outline's drawer the Graph is built anew on the picture and
    // draws its cards a frame later: the same holds then.
    fireEvent.click(view.getByTestId("workgraph-focus-exit"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
    fireEvent.click(view.getByTestId("workgraph-panel-item:sign"));
    view.getByTestId("workgraph-focus-item").focus();
    fireEvent.click(view.getByTestId("workgraph-focus-item"));
    expect(drawerOpen(view)).toBe(false);
    await waitFor(() => expect(focusedCard()).toBe("sign"));
    fireEvent.click(view.getByTestId("workgraph-focus-exit"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });

  it("hands a lost keyboard focus to the item's card where the drawer stays, and takes none that rests on a control", () => {
    const view = panel();
    rest(view);
    // A pane of 1,020 px: the drawer stays beside the picture. The button
    // that was pressed leaves it all the same (the item is the picture's
    // own now), and the focus with it: the item's card takes it here too.
    lay({ left: 680, width: 340 }, { left: 0, width: 680 });
    fireEvent.click(view.getByTestId("workgraph-panel-item:sign"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    view.getByTestId("workgraph-focus-item").focus();
    fireEvent.click(view.getByTestId("workgraph-focus-item"));
    expect(drawerOpen(view)).toBe(true);
    expect(view.queryByTestId("workgraph-focus-item")).toBeNull();
    expect(focusedCard()).toBe("sign");

    // A person who changes the view while the picture is shown keeps the
    // focus on the control they used: the Graph that is built anew takes
    // nothing from it.
    fireEvent.click(view.getByRole("button", { name: "Close details" }));
    const toOutline = view.getByTestId("workgraph-view-toggle:tree");
    act(() => toOutline.focus());
    fireEvent.click(toOutline);
    const toGraph = view.getByTestId("workgraph-view-toggle:graph");
    act(() => toGraph.focus());
    fireEvent.click(toGraph);
    expect(view.queryByTestId("workgraph-focus")).not.toBeNull();
    expect(document.activeElement).toBe(view.getByTestId("workgraph-view-toggle:graph"));
    fireEvent.click(view.getByTestId("workgraph-focus-exit"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });
});

describe("WorkGraph panel, the Graph's cards when an item is opened", () => {
  beforeEach(() => __workGraphPanelTest.resetPageMemory());

  /// A pane of 1,200 px whose Graph has a canvas of 860 by 480 px with the
  /// drawer beside it (a unit environment lays nothing out, so the boxes are
  /// given), over a ledger with fourteen pairs under no goal, each a row of
  /// the Graph: "first13" blocks "then13", in the last row, below what the
  /// canvas shows of the picture's start.
  function graphOfPairs() {
    const rect = (left: number, width: number) =>
      ({ left, right: left + width, top: 0, bottom: 480, width, height: width ? 480 : 0, x: left, y: 0, toJSON: () => ({}) }) as DOMRect;
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
      if (this.classList.contains("cc-drawer-layout__drawer")) return rect(860, 340);
      if (this.classList.contains("cc-drawer-layout__main")) return rect(0, 860);
      if (this.classList.contains("workgraph__measure")) return rect(0, 1200);
      if (this.getAttribute("aria-roledescription") === "graph") return rect(0, 860);
      return rect(0, 0);
    });
    const pairs = Array.from({ length: 14 }, (_, index) => [
      item(`first${index}`, 30 + 2 * index, { title: `Prepare lot ${index}` }),
      item(`then${index}`, 31 + 2 * index, { title: `Ship lot ${index}` }),
    ]);
    const view = panel(data({
      items: [...ITEMS, ...pairs.flat()],
      edges: [
        ...EDGES,
        ...pairs.map(([first, then]): WorkGraphWireEdge => ({ kind: "blocks", from_id: first.id, to_id: then.id })),
      ],
    }));
    rest(view);
    const numbers = (transform: string | null | undefined) => (transform?.match(/-?[0-9.]+/g) ?? []).map(Number);
    const card = (id: string) => view.container.querySelector(`[data-testid="workgraph-graph-node"][data-item-id="${id}"]`);
    /// Where the Graph has put its picture: the move and the scale.
    const picture = () => numbers(view.container.querySelector(".cc-viz-world")?.getAttribute("transform"));
    /// Where each card lies in the picture. A pan or a zoom changes none of
    /// these: they move the picture, not a card in it.
    const places = () => Object.fromEntries(
      Array.from(view.container.querySelectorAll('[data-testid="workgraph-graph-node"]'))
        .map((element) => [element.getAttribute("data-item-id"), element.getAttribute("transform")]),
    );
    /// Whether the item's card lies on the canvas, by where the Graph has
    /// put the picture and the card in it.
    const onCanvas = (id: string) => {
      const [moveX, moveY, zoom] = picture();
      const [x, y] = numbers(card(id)?.getAttribute("transform"));
      const left = x * zoom + moveX;
      const top = y * zoom + moveY;
      return left >= 0 && left <= 860 && top >= 0 && top <= 480;
    };
    /// The time the Graph takes to move its cards and its view.
    const settled = () => act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 520));
    });
    const title = () => view.queryByTestId("workgraph-graph-detail")?.querySelector(".workgraph-graph__detail-title")?.textContent;
    return { view, card, picture, places, onCanvas, settled, title };
  }

  it("moves no card when a card is selected", async () => {
    const { view, card, places, settled, title } = graphOfPairs();
    fireEvent.click(view.getByTestId("workgraph-show-diagram"));
    await settled();
    const before = places();
    expect(Object.keys(before).includes("first13")).toBe(true);
    // The graph selects on a pointer press and release, as a mouse click does.
    const pressed = card("first13")!;
    fireEvent.pointerDown(pressed, { button: 0, pointerId: 1, clientX: 10, clientY: 10 });
    fireEvent.pointerUp(pressed, { button: 0, pointerId: 1, clientX: 10, clientY: 10 });
    await settled();
    expect(title()).toBe("Prepare lot 13");
    // The item's drawer is open, and every card lies where it lay.
    expect(places()).toEqual(before);
    fireEvent.click(view.getByRole("button", { name: "Close details" }));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });

  it("brings the linked item's card into view when a link in the drawer is followed, and leaves the zoom alone", async () => {
    const { view, picture, onCanvas, settled, title } = graphOfPairs();
    // The item is opened in the Outline, where a row can be asked for by its
    // id. The Graph starts at that card, beside its drawer. Scroll back
    // to the start until the item this one blocks is off the canvas.
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
    fireEvent.click(view.getByTestId("workgraph-panel-item:first13"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    await settled();
    expect(title()).toBe("Prepare lot 13");
    expect(onCanvas("first13")).toBe(true);
    fireEvent.wheel(view.getByTestId("workgraph-graph-frame"), { deltaY: -1200, clientX: 300, clientY: 200 });
    await settled();
    expect(onCanvas("then13")).toBe(false);
    const zoom = picture()[2];

    // The drawer lists what the item blocks: the link opens that item, and
    // the Graph moves to its card.
    const link = Array.from(view.getByTestId("workgraph-graph-detail").querySelectorAll("button"))
      .find((button) => button.textContent === "Ship lot 13")!;
    fireEvent.click(link);
    await settled();
    expect(title()).toBe("Ship lot 13");
    expect({ onCanvas: onCanvas("then13"), zoom: picture()[2] }).toEqual({ onCanvas: true, zoom });
    fireEvent.click(view.getByRole("button", { name: "Close details" }));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });
});

describe("WorkGraph panel, a runtime with and without a WorkGraph", () => {
  const NOT_SET_UP = "WorkGraph isn't set up on this runtime";
  const mounted = (snapshot: WorkGraphPanelData) => <WorkGraphPanel data={snapshot} canManage={false} onRefresh={() => {}} />;
  const without = () => data({ items: [], edges: [], readyItemIds: [], unavailable: true });
  /// What rendering the same panel again threw: React refuses a panel that
  /// calls another number of hooks than it did before.
  const rendersAgain = (view: View, snapshot: WorkGraphPanelData) => {
    try {
      view.rerender(mounted(snapshot));
      return "nothing thrown";
    } catch (error) {
      return String((error as Error).message);
    }
  };

  beforeEach(() => {
    // React reports the same failure on the console before it throws.
    vi.spyOn(console, "error").mockImplementation(() => {});
  });

  it("stays one panel when its runtime turns out to have no WorkGraph, and when one that has follows", () => {
    const view = render(mounted(data()));
    rest(view);
    expect(view.container.textContent?.includes("Ship the release")).toBe(true);
    // The read answers that this runtime runs no WorkGraph service.
    expect(rendersAgain(view, without())).toBe("nothing thrown");
    expect(view.container.textContent?.includes(NOT_SET_UP)).toBe(true);
    // The person picks a runtime that has one.
    expect(rendersAgain(view, data())).toBe("nothing thrown");
    expect(view.container.textContent?.includes("Ship the release")).toBe(true);
  });
});

describe("WorkGraph panel navigation", () => {
  it("opens a finished item another panel links to although finished items are hidden", () => {
    const done = vi.fn();
    const view = render(
      <NavigationFocusProvider value={{ request: { kind: "work-item", id: "notes", serial: 7 }, done }}>
        <WorkGraphPanel data={data()} canManage={false} onRefresh={() => {}} />
      </NavigationFocusProvider>,
    );
    expect(done.mock.calls.map((call) => call[0])).toEqual([7]);
    expect(pressed(view, "workgraph-show-finished")).toBe(false);
    expect(graphIds(view).includes("notes")).toBe(true);
    expect(view.getByTestId("workgraph-graph-detail").querySelector(".workgraph-graph__detail-title")?.textContent).toBe("Write the notes");
    // The panel remembers its view between mounts: leave it in the Outline.
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });
});

describe("WorkGraph panel at colony scale", () => {
  const snapshot = () => data({
    items: Array.from({ length: 520 }, (_, i) => item("task-" + (i + 1), i, {
      title: "Manifest " + (i + 1),
      owner: owner("member-" + i, "Transfer worker " + (i + 1)),
      labels: ["Release " + (i + 1)],
    })),
    edges: [], readyItemIds: [],
  });

  it.each([390, 1200])("waits for the pane width before building a cached outline at %ipx", (width) => {
    __workGraphPanelTest.resetPageMemory();
    const rect = HTMLElement.prototype.getBoundingClientRect;
    const rowsAtMeasurement: number[] = [];
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      if (!this.classList.contains("workgraph__measure")) return rect.call(this);
      rowsAtMeasurement.push(document.querySelectorAll(".workgraph-row").length);
      return new DOMRect(0, 0, width, 0);
    });
    const view = panel(snapshot());
    expect(rowsAtMeasurement[0]).toBe(0);
    expect(view.getByTestId("workgraph-cards").dataset.size).toBe("25");
    expect(outlineIds(view)).toEqual([]);
    expect(view.queryByTestId("workgraph-graph-frame")).toBeNull();
  });

  it("keeps the Impact ranking and starts on the first page of new search results", () => {
    const ledger = snapshot();
    ledger.items.slice(0, 400).forEach(row => { row.labels = ["Sprint"]; });
    ledger.edges = ledger.items.slice(1).map((row, i) => ({
      kind: "blocks", from_id: ledger.items[i]!.id, to_id: row.id,
    }));
    const view = panel(ledger);
    rest(view);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    const overview = view.getByTestId("workgraph-overview");
    fireEvent.click(within(overview).getByRole("button", { name: "Impact" }));
    const order = () => view.getByLabelText("Rank blockers by") as HTMLSelectElement;
    const page = () => view.getByLabelText("Page of blockers") as HTMLInputElement;
    fireEvent.change(order(), { target: { value: "sole" } });
    fireEvent.click(view.getByLabelText("Next blockers"));
    expect(page().value).toBe("2");
    const search = view.getByTestId("workgraph-search");
    search.focus();
    fireEvent.change(search, { target: { value: "Sprint" } });
    expect(scope(view)).toContain("400 of 520");
    expect(view.getByTestId("workgraph-overview")).toBe(overview);
    expect(page().value).toBe("1");
    expect(order().value).toBe("sole");
    expect(document.activeElement).toBe(search);
    fireEvent.keyDown(search, { key: "Escape" });
    expect(order().value).toBe("sole");
    rest(view);
  });

  it("searches outside the open group without losing the selected grouping or stealing focus", () => {
    const view = panel(snapshot());
    rest(view);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    const overview = view.getByTestId("workgraph-overview");
    fireEvent.click(within(overview).getByRole("button", { name: "Holder" }));
    fireEvent.click(overview.querySelector<HTMLButtonElement>("button[data-group]")!);
    expect(overview.querySelector('[data-section="items"]')).not.toBeNull();
    const search = view.getByTestId("workgraph-search");
    search.focus();
    fireEvent.change(search, { target: { value: "Manifest 4" } });
    expect(overview.querySelector('[data-section="items"]')).toBeNull();
    expect(overview.querySelector('[data-section="holder"]')).not.toBeNull();
    expect(document.activeElement).toBe(search);
    rest(view);
  });

  it("offers a direct jump to the last page, searches the full snapshot and keeps the selected item in the outline", () => {
    const view = panel(snapshot());
    rest(view);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
    const pager = () => view.getByLabelText("Select range of outline rows") as HTMLSelectElement;
    expect(outlineIds(view)).toHaveLength(48);
    fireEvent.change(pager(), { target: { value: "10" } });
    expect(outlineIds(view)).toHaveLength(40);
    expect(outlineIds(view).at(-1)).toBe("task-520");
    fireEvent.click(view.getByTestId("workgraph-panel-item:task-520"));
    expect(view.getByTestId("workgraph-graph-detail").textContent).toContain("Manifest 520");
    fireEvent.click(view.getByLabelText("Previous outline rows"));
    expect(view.queryByTestId("workgraph-graph-detail")).toBeNull();
    fireEvent.change(view.getByTestId("workgraph-search"), { target: { value: "transfer manifest 128" } });
    expect(outlineIds(view)).toEqual(["task-128"]);
    rest(view);
    expect(pager().value).toBe("0");
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    expect(view.getByTestId("workgraph-overview").textContent).toContain("520 items");
    expect(view.queryByTestId("workgraph-graph-frame")).toBeNull();
    fireEvent.click(view.getByTestId("workgraph-show-diagram"));
    fireEvent.click(view.getByTestId("workgraph-graph-overflow"));
    expect(pager().value).toBe("0");
    expect(view.getByTestId("workgraph-view-toggle:tree")).toBe(document.activeElement);
  });

  it("keeps a shared goal bounded and follows a dependency to its row on another page", () => {
    const children = snapshot().items;
    const goal = item("batch", 0, {
      revision: 17,
      evidence_refs: children.map(child => ({ label: "Report " + child.title })),
    });
    const pause = vi.fn();
    const confirm = vi.fn();
    const view = render(<WorkGraphPanel canManage onRefresh={() => {}}
      onAttentionPause={pause} onGoalConfirm={confirm}
      data={data({
        items: [goal, ...children],
        edges: [
          ...children.map(child => parent(child.id!, "batch")),
          ...children.slice(0, -1).map(child => ({ kind: "blocks", from_id: child.id, to_id: "task-520" })),
        ],
        readyItemIds: [],
        attention: children.map((child, i) => ({
          binding_id: "binding-" + (i + 1), work_ref: { item_id: "batch" },
          target: { kind: "session", session_id: "worker-" + (i + 1) },
          mode: "pursue", status: { state: "active" }, machine_state: { revision: i + 2 },
        })),
      })}
    />);
    rest(view);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
    expect(view.container.querySelectorAll(".workgraph-binding")).toHaveLength(8);
    fireEvent.click(view.getByTestId("workgraph-goal-open:batch"));
    const drawer = () => view.getByTestId("workgraph-graph-detail");
    const search = (what: string, value: string) =>
      fireEvent.change(within(drawer()).getByTestId("workgraph-" + what + "-search"), { target: { value } });
    expect(drawer().querySelectorAll(".workgraph-binding")).toHaveLength(8);
    expect(drawer().querySelectorAll(".workgraph-drawer__link")).toHaveLength(12);
    expect(drawer().querySelectorAll(".workgraph-drawer__evidence li")).toHaveLength(8);
    search("agents", "worker-520");
    const agent = within(drawer()).getByTestId("workgraph-panel-binding:binding-520");
    fireEvent.click(within(agent).getByText("Pause"));
    fireEvent.click(within(agent).getByText("Confirm"));
    expect(pause).toHaveBeenCalledWith({ bindingId: "binding-520", revision: 521 });
    expect(confirm).toHaveBeenCalledWith({ bindingId: "binding-520", revision: 17 });
    search("evidence", "520 report");
    expect(drawer().querySelector(".workgraph-drawer__evidence")?.textContent).toBe("Report Manifest 520");
    search("items", "manifest 520");
    fireEvent.click(within(drawer()).getByText("Manifest 520"));
    expect(drawer().querySelectorAll(".workgraph-drawer__link")).toHaveLength(12);
    search("blockers", "manifest 305");
    fireEvent.click(within(drawer()).getByText("Manifest 305"));
    expect(document.activeElement).toBe(drawer().querySelector(".cc-drawer__title"));
    fireEvent.keyDown(drawer(), { key: "Escape" });
    expect(view.getByTestId("workgraph-panel-item:task-305").contains(document.activeElement)).toBe(true);
    expect(view.container.querySelectorAll(".workgraph-binding")).toHaveLength(8);
  });

  it("finds holders and labels beyond the mounted options and toggles several without closing", () => {
    const view = panel(snapshot());
    rest(view);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
    fireEvent.click(view.getByTestId("workgraph-filter-holder"));
    const input = view.getByRole("combobox", { name: "Search holders" });
    expect(view.getAllByRole("option").length).toBeLessThan(80);
    for (const id of ["520", "414"]) {
      fireEvent.change(input, { target: { value: "transfer " + id } });
      fireEvent.keyDown(input, { key: "Enter" });
      expect(view.getByRole("option", { selected: true }).textContent).toContain("Transfer worker " + id);
    }
    expect(outlineIds(view)).toEqual(["task-414", "task-520"]);
    const menu = within(view.getByRole("dialog", { name: "Filter by holder" }));
    fireEvent.click(menu.getByText("Clear"));
    fireEvent.click(menu.getByText("Done"));
    expect(view.getByTestId("workgraph-filter-holder")).toBe(document.activeElement);
    fireEvent.click(view.getByTestId("workgraph-filter-label"));
    const labels = view.getByRole("combobox", { name: "Search labels" });
    fireEvent.change(labels, { target: { value: "520" } });
    fireEvent.click(view.getByRole("option", { name: /Release 520/ }));
    expect(outlineIds(view)).toEqual(["task-520"]);
    fireEvent.click(within(view.getByRole("dialog", { name: "Filter by label" })).getByText("Done"));
    rest(view);
  });
});

describe("WorkGraph card browser", () => {
  beforeEach(() => __workGraphPanelTest.resetPageMemory());
  afterEach(() => __workGraphPanelTest.resetPageMemory());

  function open(snapshot = data()) {
    const view = panel(snapshot);
    const id = (name: string) => view.getByTestId(`workgraph-${name}`);
    fireEvent.click(id("view-toggle:cards"));
    const tasks = () => Array.from(id("card-items").querySelectorAll<HTMLButtonElement>("[data-item-id]"));
    const keys = () => tasks().map(task => task.dataset.itemId);
    const pick = (option: string, value: string) => fireEvent.change(id(`card-${option}`), { target: { value } });
    return { view, id, tasks, keys, pick };
  }

  it("opens compact, presents each match once and keeps status and order across size changes", () => {
    const { view, id, tasks, keys, pick } = open();
    expect(view.queryByTestId("workgraph-graph-frame")).toBeNull();
    expect(id("cards").dataset.size).toBe("25");
    expect(keys()).toEqual(["sign", "tag", "triage", "build", "ship"]);
    expect(tasks()[0].textContent).toContain("Waiting on 1");
    expect(tasks()[3].textContent).toContain("Blocks 1");
    pick("order", "blocking");
    expect(keys()[0]).toBe("build");
    fireEvent.click(id("graph-zoom:in"));
    expect(id("cards").dataset.size).toBe("50");
    fireEvent.wheel(tasks()[0], { ctrlKey: true, deltaY: -120 });
    expect(id("cards").dataset.size).toBe("100");
    expect(tasks().find(task => task.dataset.itemId === "sign")?.textContent).toContain("hardware key");
    fireEvent.keyDown(tasks()[0], { key: "-" });
    expect(id("cards").dataset.size).toBe("50");
    pick("size", "25");
    expect(keys()[0]).toBe("build");
    pick("order", "newest");
    expect(keys()[0]).toBe("triage");
    pick("order", "oldest");
    expect(keys()[0]).toBe("ship");
  });

  it("keeps all grouping modes reachable and leaves a vanished group after refresh", () => {
    const { view, id, keys, pick } = open();
    const group = (key: string) => id("card-groups").querySelector<HTMLButtonElement>(`[data-group="${key}"]`)!;
    fireEvent.click(group("holder:agent:planner"));
    expect(keys()).toEqual(["triage", "ship"]);
    pick("by", "status");
    fireEvent.click(group("status:ready"));
    expect(keys()).toEqual(["tag", "triage"]);
    fireEvent.click(id("card-clear"));
    expect(keys()).toHaveLength(5);
    pick("by", "goal");
    fireEvent.click(group("goal:ship"));
    expect(keys()).toEqual(["sign", "tag", "build", "ship"]);
    fireEvent.click(id("view-toggle:tree"));
    fireEvent.click(id("view-toggle:cards"));
    expect(keys()).toEqual(["sign", "tag", "build", "ship"]);
    view.rerender(<WorkGraphPanel data={data({ edges: [] })} canManage={false} onRefresh={() => {}} />);
    expect(keys()).toHaveLength(5);
    expect(view.queryByTestId("workgraph-card-clear")).toBeNull();
    pick("by", "none");
    expect(view.queryByTestId("workgraph-card-groups")).toBeNull();
    expect(keys()).toHaveLength(5);
  });

  it("scopes priority, holder and status counts, clears filters, and jumps directly to failures", () => {
    const items = ITEMS.map(row => row.id === "sign" || row.id === "tag" ? { ...row, priority: "high" } : row);
    const { view, id, keys, pick } = open(data({ items }));
    choose(view, "priority", "high");
    expect(keys()).toEqual(["sign", "tag"]);
    expect(id("filter:ready").textContent).toContain("1");
    fireEvent.click(id("filter:blocked"));
    expect(keys()).toEqual(["sign"]);
    expect(scope(view)).toContain("Showing 1 of 5");
    fireEvent.click(id("filters-clear"));
    expect(keys()).toHaveLength(5);
    pick("by", "priority");
    fireEvent.click(id("card-groups").querySelector<HTMLButtonElement>('[data-group="priority:high"]')!);
    expect(keys()).toEqual(["sign", "tag"]);
    fireEvent.click(id("filter:ready"));
    expect(keys()).toEqual(["tag"]);
    fireEvent.click(id("card-failures"));
    expect(keys()).toEqual(["broken"]);
    expect(pressed(view, "workgraph-show-finished")).toBe(true);
    fireEvent.click(id("show-finished"));
    expect(keys()).toHaveLength(5);
  });

  it("carries an open group from Other work through both routes into Cards without adding goal work", () => {
    const items = [...ITEMS, ...Array.from({ length: 40 }, (_, i) => item("extra-" + i, 50 + i))];
    const { id, keys } = open(data({ items }));
    fireEvent.click(id("view-toggle:graph"));
    const group = id("overview").querySelector<HTMLButtonElement>('[data-group="holder:agent:planner"]')!;
    fireEvent.click(group);
    for (const control of ["view-toggle:cards", "show-cards"]) {
      fireEvent.click(id(control));
      expect(keys()).toEqual(["triage"]);
      fireEvent.click(id("card-outside-goals"));
      expect(keys()).toEqual(["triage", "ship"]);
      fireEvent.click(id("view-toggle:graph"));
    }
  });

  it("does not infer a missing prerequisite for a card read outside the snapshot", () => {
    const snapshot = data({ readyItemIds: ["tag"] });
    const { view, tasks } = open({ ...snapshot, outsideSnapshotIds: ["triage"] });
    const triage = () => tasks().find(task => task.dataset.itemId === "triage")!.textContent;
    expect(triage()).toContain("Open");
    expect(triage()).not.toContain("Waiting on unseen work");
    view.rerender(<WorkGraphPanel data={snapshot} canManage={false} onRefresh={() => {}} />);
    expect(triage()).toContain("Waiting on unseen work");
  });

  it("never calls a finished card waiting, but a failed source can still block open work", () => {
    const { id, tasks } = open(data({ edges: [
      ...EDGES,
      { kind: "blocks", from_id: "build", to_id: "broken" },
      { kind: "blocks", from_id: "build", to_id: "old-fix" },
      { kind: "blocks", from_id: "build", to_id: "notes" },
      { kind: "blocks", from_id: "broken", to_id: "sign" },
    ] }));
    fireEvent.click(id("show-finished"));
    const card = (key: string) => tasks().find(task => task.dataset.itemId === key)!.textContent;
    expect(card("sign")).toContain("Waiting on 2");
    expect(card("broken")).toContain("Blocks 1");
    expect(card("build")).toContain("Blocks 1");
    for (const key of ["broken", "old-fix", "notes"]) expect(card(key)).not.toContain("Waiting on");
  });

  it("View failed clears a conflicting search and holder without changing how status chips combine", () => {
    const { view, id, keys } = open();
    choose(view, "holder", "agent:planner");
    fireEvent.change(id("search"), { target: { value: "triage" } });
    expect(keys()).toEqual(["triage"]);
    fireEvent.click(id("card-failures"));
    expect(keys()).toEqual(["broken"]);
    expect((id("search") as HTMLInputElement).value).toBe("");
    expect(scope(view)).toContain("Showing 1 of 12");
    expect(pressed(view, "workgraph-filter:failed")).toBe(true);
    fireEvent.click(id("filter:ready"));
    expect(keys()).toEqual(["broken", "tag", "triage"]);
  });

  it("steps through matching items inside the drawer and returns focus to the current card", () => {
    const { view, id, tasks, pick } = open();
    pick("order", "oldest");
    fireEvent.click(tasks()[0]);
    expect(id("graph-detail").textContent).toContain("Ship the release");
    fireEvent.click(view.getByLabelText("Next work item"));
    expect(id("graph-detail").textContent).toContain("Build the binaries");
    fireEvent.keyDown(id("graph-detail").querySelector("h3")!, { key: "ArrowDown" });
    expect(id("graph-detail").textContent).toContain("Sign the binaries");
    fireEvent.keyDown(id("graph-detail"), { key: "Escape" });
    expect(document.activeElement).toBe(tasks()[2]);
    fireEvent.keyDown(tasks()[2], { key: "End" });
    expect(document.activeElement).toBe(tasks().at(-1));
    fireEvent.click(tasks()[1]);
    fireEvent.change(id("search"), { target: { value: "binaries" } });
    expect(view.queryByTestId("workgraph-graph-detail")).toBeNull();
    expect(tasks().map(task => task.dataset.itemId)).toEqual(["build", "sign"]);
  });
});
