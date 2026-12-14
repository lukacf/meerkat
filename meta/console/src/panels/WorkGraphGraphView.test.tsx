import { act, fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { WorkGraphWireEdge, WorkGraphWireItem } from "../types";
import { WorkGraphAgents, WorkGraphGraphView } from "./WorkGraphGraphView";
import { NavigationFocusProvider } from "../lib/navigation-focus";
import { WorkGraphPanel } from "./WorkGraphPanel";
import type { WorkGraphPanelData } from "./WorkGraphPanel";

// DOM assertions compare booleans and strings, never elements.

function item(id: string, createdAt: string, overrides: Partial<WorkGraphWireItem> = {}): WorkGraphWireItem {
  return { id, title: id, status: "open", created_at: createdAt, updated_at: createdAt, revision: 1, ...overrides } as WorkGraphWireItem;
}

// A goal and three children in its frame; the running child blocks the stuck one.
const items = [
  item("root", "2026-07-08T08:00:00Z", { title: "Ship it" }),
  item("child-run", "2026-07-08T08:10:00Z", { status: "in_progress" }),
  item("child-done", "2026-07-08T08:20:00Z", { status: "completed" }),
  item("child-stuck", "2026-07-08T08:30:00Z", { status: "blocked" }),
];
const edges: WorkGraphWireEdge[] = [
  { kind: "parent", from_id: "child-run", to_id: "root" },
  { kind: "parent", from_id: "child-done", to_id: "root" },
  { kind: "parent", from_id: "child-stuck", to_id: "root" },
  { kind: "blocks", from_id: "child-run", to_id: "child-stuck" },
];

/// jsdom lays nothing out: give every element a canvas-sized box so the
/// view measures a frame and fits into it.
function sizeTheCanvas(width = 900, height = 520) {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({
    x: 0, y: 0, top: 0, left: 0, right: width, bottom: height, width, height, toJSON: () => ({}),
  } as DOMRect);
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(width);
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(height);
}

beforeEach(() => {
  // jsdom has no canvas; text measures fall back to their estimates.
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
});
afterEach(() => vi.restoreAllMocks());

const nodeIds = (root: HTMLElement) =>
  Array.from(root.querySelectorAll('[data-testid="workgraph-graph-node"]')).map((node) => node.getAttribute("data-item-id"));

describe("WorkGraph reassignment", () => {
  it("requires a new choice after a worker disappears and a new review after the binding changes", () => {
    const assign = vi.fn();
    const directory = [{ key: "worker-520", label: "Reviewer", detail: "worker-520", search: "reviewer worker-520" }];
    const row = (revision: number, agents = directory) => (
      <WorkGraphAgents className="" canManage
        bindings={[{ binding_id: "lead", mode: "coordinate", status: { state: "active" }, machine_state: { revision } }]}
        goalRevisionOf={() => 4} handlers={{ onAttentionReassign: assign, reassignChoices: () => agents }}
      />
    );
    const view = render(row(7));
    const open = view.getByRole("button", { name: "Reassign" });
    fireEvent.click(open);
    const input = view.getByLabelText("New agent");
    expect(document.activeElement === input).toBe(true);
    fireEvent.click(view.getByRole("button", { name: "Find an agent on this team" }));
    fireEvent.keyDown(view.getByRole("combobox"), { key: "Enter" });
    const submit = view.getByRole("button", { name: "Assign" }) as HTMLButtonElement;
    expect((input as HTMLInputElement).value).toBe("worker-520");
    expect(submit.disabled).toBe(false);
    expect(assign).not.toHaveBeenCalled();

    view.rerender(row(7, []));
    expect(view.getByRole("status").textContent).toContain("no longer listed");
    expect(submit.disabled).toBe(true);
    fireEvent.keyDown(input, { key: "Enter" });
    expect(assign).not.toHaveBeenCalled();
    fireEvent.change(input, { target: { value: "manual" } });
    expect(submit.disabled).toBe(false);
    view.rerender(row(8));
    expect(view.getByRole("status").textContent).toContain("assignment changed");
    expect(submit.disabled).toBe(true);
    fireEvent.keyDown(input, { key: "Enter" });
    expect(assign).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: "Escape" });
    expect(document.activeElement === open).toBe(true);

    fireEvent.click(open);
    const updated = view.getByLabelText("New agent");
    fireEvent.change(updated, { target: { value: "  manual  " } });
    fireEvent.keyDown(updated, { key: "Enter", isComposing: true });
    fireEvent.keyDown(updated, { key: "Enter", repeat: true });
    expect(assign).not.toHaveBeenCalled();
    fireEvent.keyDown(updated, { key: "Enter" });
    expect(assign).toHaveBeenCalledExactlyOnceWith({ bindingId: "lead", identity: "manual", revision: 8 });
  });
});

describe("WorkGraphGraphView keyboard", () => {
  it("is one tab stop: arrow keys move focus between nodes, Enter and Space select", () => {
    const onSelect = vi.fn();
    const view = render(<WorkGraphGraphView items={items} edges={edges} attention={[]} onSelect={onSelect} />);
    const nodes = view.getAllByTestId("workgraph-graph-node");
    expect(nodes.length).toBe(4);
    const tabStops = () => view.getAllByTestId("workgraph-graph-node")
      .filter((element) => element.getAttribute("tabindex") === "0")
      .map((element) => element.getAttribute("data-item-id"));
    expect(tabStops().length).toBe(1);
    const focusedId = () => document.activeElement?.getAttribute("data-item-id") ?? null;
    const press = (key: string) => fireEvent.keyDown(document.activeElement as Element, { key });

    const first = nodes.find((element) => element.getAttribute("tabindex") === "0") as unknown as SVGGElement;
    act(() => first.focus());
    const visited = new Set([focusedId()]);
    for (const key of ["ArrowRight", "ArrowDown", "ArrowDown", "ArrowLeft", "End", "Home"]) {
      press(key);
      visited.add(focusedId());
    }
    expect(visited.size > 1).toBe(true);
    // Moving focus never selects; Enter and Space do.
    expect(onSelect.mock.calls.length).toBe(0);
    press("Enter");
    expect(onSelect.mock.calls.length > 0).toBe(true);
    expect(onSelect.mock.calls[onSelect.mock.calls.length - 1][0]).toBe(focusedId());
  });

  it("makes the selected node the tab stop and marks it", () => {
    const view = render(<WorkGraphGraphView items={items} edges={edges} attention={[]} selectedId="child-done" />);
    const stops = view.getAllByTestId("workgraph-graph-node")
      .filter((element) => element.getAttribute("tabindex") === "0")
      .map((element) => element.getAttribute("data-item-id"));
    expect(stops).toEqual(["child-done"]);
    const selected = view.getAllByTestId("workgraph-graph-node").find((element) => element.getAttribute("data-item-id") === "child-done");
    expect(selected?.getAttribute("aria-pressed")).toBe("true");
  });
});

describe("WorkGraphGraphView refresh", () => {
  it("never refits after the person moved the view, even when the data changes", () => {
    sizeTheCanvas();
    const view = render(<WorkGraphGraphView items={items} edges={edges} attention={[]} />);
    const transform = () => view.getByTestId("workgraph-graph-viewport").getAttribute("transform");
    const fitted = transform();
    fireEvent.click(view.getByTestId("workgraph-graph-zoom:in"));
    const moved = transform();
    expect(moved === fitted).toBe(false);
    // A refresh: fresh objects, one item finished, one item added.
    const refreshed = [
      ...items.map((entry) => ({ ...entry, status: entry.id === "child-run" ? "completed" : entry.status })),
      item("child-new", "2026-07-08T08:40:00Z"),
    ];
    view.rerender(
      <WorkGraphGraphView items={refreshed} edges={[...edges, { kind: "parent", from_id: "child-new", to_id: "root" }]} attention={[]} />,
    );
    expect(nodeIds(view.container).includes("child-new")).toBe(true);
    expect(transform()).toBe(moved);
    // Fit hands the view back to the data.
    fireEvent.click(view.getByTestId("workgraph-graph-fit"));
    expect(transform() === moved).toBe(false);
  });
});

describe("WorkGraphGraphView chrome", () => {
  it("floats nothing on the picture: the zoom controls sit in the bar below, with the level", () => {
    sizeTheCanvas();
    const view = render(<WorkGraphGraphView items={items} edges={edges} attention={[]} />);
    const frame = view.getByTestId("workgraph-graph-frame");
    expect(frame.querySelectorAll(".cc-viz-legend, .cc-viz-controls, .cc-viz-minimap").length).toBe(0);
    const fit = view.getByTestId("workgraph-graph-fit");
    expect(frame.contains(fit)).toBe(false);
    const level = () => view.getByTestId("workgraph-graph-zoom:reset").textContent ?? "";
    const before = level();
    expect(/^\d+%$/.test(before)).toBe(true);
    fireEvent.click(view.getByTestId("workgraph-graph-zoom:in"));
    return waitFor(() => expect(level() === before).toBe(false));
  });

  it("draws only the link kinds the header menu leaves on", () => {
    const relations = (root: HTMLElement) =>
      Array.from(root.querySelectorAll('[data-testid="workgraph-graph-edge"]')).map((edge) => edge.getAttribute("data-relation"));
    const view = render(<WorkGraphGraphView items={items} edges={edges} attention={[]} />);
    expect(relations(view.container).includes("blocks")).toBe(true);
    view.rerender(<WorkGraphGraphView items={items} edges={edges} attention={[]} hiddenRelations={["blocks"]} />);
    expect(relations(view.container).includes("blocks")).toBe(false);
  });
});

describe("WorkGraphGraphView goal zoom", () => {
  it("zooms to a goal when its header is double-clicked, and opens it", () => {
    sizeTheCanvas();
    const onSelect = vi.fn();
    const twoGoals = [...items, item("other", "2026-07-08T07:00:00Z", { title: "Other goal" }), item("other-a", "2026-07-08T07:10:00Z")];
    const view = render(
      <WorkGraphGraphView
        items={twoGoals}
        edges={[...edges, { kind: "parent", from_id: "other-a", to_id: "other" }]}
        attention={[]}
        onSelect={onSelect}
      />,
    );
    const transform = () => view.getByTestId("workgraph-graph-viewport").getAttribute("transform");
    const fitted = transform();
    const header = view.getAllByTestId("workgraph-graph-node").find((element) => element.getAttribute("data-item-id") === "root")!;
    fireEvent.doubleClick(header);
    expect(onSelect.mock.calls.map((call) => call[0]).includes("root")).toBe(true);
    expect(transform() === fitted).toBe(false);
  });
});

describe("WorkGraphGraphView reveal", () => {
  it("pans an item another panel asked for into view, and leaves the zoom alone", async () => {
    sizeTheCanvas();
    const view = render(<WorkGraphGraphView items={items} edges={edges} attention={[]} />);
    const transform = () => view.getByTestId("workgraph-graph-viewport").getAttribute("transform") ?? "";
    const scale = () => /scale\(([\d.]+)\)/.exec(transform())?.[1];
    for (let step = 0; step < 8; step += 1) fireEvent.click(view.getByTestId("workgraph-graph-zoom:in"));
    const zoomed = transform();
    const zoomedScale = scale();
    // The goal's header sits at the frame's top left, off screen at this zoom.
    view.rerender(<WorkGraphGraphView items={items} edges={edges} attention={[]} revealRequest={{ id: "root" }} />);
    await waitFor(() => expect(transform() === zoomed).toBe(false));
    expect(scale()).toBe(zoomedScale);
  });
});

describe("WorkGraphGraphView drawer", () => {
  it("opens on a node and says what blocks the item and what it unblocks", async () => {
    const onSelect = vi.fn();
    const view = render(<WorkGraphGraphView items={items} edges={edges} attention={[]} onSelect={onSelect} />);
    const stuck = view.getAllByTestId("workgraph-graph-node").find((element) => element.getAttribute("data-item-id") === "child-stuck")!;
    // The graph selects on a pointer press and release, as a mouse click does.
    fireEvent.pointerDown(stuck, { button: 0, pointerId: 1, clientX: 10, clientY: 10 });
    fireEvent.pointerUp(stuck, { button: 0, pointerId: 1, clientX: 10, clientY: 10 });
    expect(onSelect.mock.calls.map((call) => call[0])).toEqual(["child-stuck"]);

    await act(async () => {
      view.rerender(<WorkGraphGraphView items={items} edges={edges} attention={[]} onSelect={onSelect} selectedId="child-stuck" />);
    });
    const drawer = view.getByTestId("workgraph-graph-detail");
    expect(drawer.querySelectorAll("h1, h2, h3, h4, h5, h6").length).toBe(1);
    expect(drawer.querySelectorAll("[data-status]").length).toBe(1);
    expect(drawer.querySelector("[data-status]")?.getAttribute("data-status")).toBe("blocked");
    expect(view.getByTestId("workgraph-drawer:blocked-by").textContent?.includes("child-run")).toBe(true);
    // The blocker is a link: choosing it selects it.
    const link = Array.from(view.getByTestId("workgraph-drawer:blocked-by").querySelectorAll("button"))
      .find((button) => button.textContent === "child-run")!;
    fireEvent.click(link);
    expect(onSelect.mock.calls[onSelect.mock.calls.length - 1][0]).toBe("child-run");
  });
});

function panelData(overrides: Partial<WorkGraphPanelData> = {}): WorkGraphPanelData {
  return {
    items,
    edges: [...edges, { kind: "blocks", from_id: "child-stuck", to_id: "root" }],
    attention: [],
    events: [],
    capturedAt: "2026-07-08T09:00:00Z",
    readyItemIds: [],
    unavailable: false,
    denied: false,
    error: null,
    ...overrides,
  };
}

describe("WorkGraphPanel", () => {
  it("keeps the outline in jsdom (no width) and offers the graph", () => {
    const view = render(<WorkGraphPanel data={panelData()} canManage={false} onRefresh={() => {}} />);
    expect(view.queryByTestId("workgraph-graph")).toBeNull();
    expect(view.getByTestId("workgraph-view-toggle:tree").getAttribute("aria-pressed")).toBe("true");
    expect(view.getByTestId("workgraph-panel-item:root").tagName).toBe("ARTICLE");
  });

  it("opens the highlighted critical path in one step from Outline", () => {
    const view = render(<WorkGraphPanel data={panelData()} canManage={false} onRefresh={() => {}} />);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
    const command = view.getByTestId("workgraph-critical-path");
    expect(command.textContent).toContain("View path");
    expect(command.hasAttribute("aria-pressed")).toBe(false);
    fireEvent.click(command);
    expect(view.getByTestId("workgraph-view-toggle:graph").getAttribute("aria-pressed")).toBe("true");
    expect(view.getByTestId("workgraph-focus").getAttribute("data-focus-id")).toBe("child-stuck");
    expect(view.getByTestId("workgraph-critical-path").getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });

  it("toggles the critical path in Graph and draws it in the accent", () => {
    const view = render(<WorkGraphPanel data={panelData()} canManage={false} onRefresh={() => {}} />);
    const toggle = view.getByTestId("workgraph-critical-path");
    // child-run blocks child-stuck, which blocks root: three steps, on.
    expect(view.getByTestId("workgraph-glance:to_finish").textContent?.includes("3")).toBe(true);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    expect(toggle.getAttribute("aria-pressed")).toBe("true");
    const accented = () => view.getAllByTestId("workgraph-graph-node")
      .filter((node) => node.classList.contains("is-accent"))
      .map((node) => node.getAttribute("data-item-id"))
      .sort();
    expect(accented()).toEqual(["child-run", "child-stuck", "root"]);
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-pressed")).toBe("false");
    expect(accented()).toEqual([]);
  });
});

describe("WorkGraphPanel link toggles", () => {
  it("offers the Graph's link kinds in the header menu, and hides one when unticked", () => {
    const view = render(<WorkGraphPanel data={panelData()} canManage={false} onRefresh={() => {}} />);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    const blocksEdges = () => Array.from(view.container.querySelectorAll('[data-testid="workgraph-graph-edge"]'))
      .filter((edge) => edge.getAttribute("data-relation") === "blocks").length;
    expect(blocksEdges() > 0).toBe(true);
    fireEvent.click(view.getByTestId("workgraph-menu"));
    const toggle = view.getByTestId("workgraph-menu:links-blocks");
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    fireEvent.click(toggle);
    expect(blocksEdges()).toBe(0);
  });
});

describe("WorkGraphPanel navigation", () => {
  it("opens an item another panel links to: the Graph, the item selected, its drawer", async () => {
    const done = vi.fn();
    const view = render(
      <NavigationFocusProvider value={{ request: { kind: "work-item", id: "child-stuck", serial: 1 }, done }}>
        <WorkGraphPanel data={panelData()} canManage={false} onRefresh={() => {}} />
      </NavigationFocusProvider>,
    );
    await act(async () => {}); // Wait for the graph to center the selected item.
    expect(done.mock.calls.map((call) => call[0])).toEqual([1]);
    expect(view.getByTestId("workgraph-view-toggle:graph").getAttribute("aria-pressed")).toBe("true");
    const drawer = view.getByTestId("workgraph-graph-detail");
    expect(drawer.querySelector(".workgraph-graph__detail-title")?.textContent).toBe("child-stuck");
  });

  it("leaves requests for other views alone", () => {
    const done = vi.fn();
    const view = render(
      <NavigationFocusProvider value={{ request: { kind: "route", id: "route-1", serial: 2 }, done }}>
        <WorkGraphPanel data={panelData()} canManage={false} onRefresh={() => {}} />
      </NavigationFocusProvider>,
    );
    expect(done.mock.calls.length).toBe(0);
    // Nothing selected: no item drawer, whichever view the panel remembers.
    expect(view.queryByTestId("workgraph-graph-detail") === null).toBe(true);
  });
});

describe("WorkGraphPanel Ready figure", () => {
  it("is the same number whatever the panel's filters show or hide", () => {
    // One open item the runtime reports ready, and one cancelled item that
    // the Graph draws only when asked to.
    const view = render(
      <WorkGraphPanel
        data={panelData({
          items: [
            ...items,
            item("child-free", "2026-07-08T08:40:00Z"),
            item("child-dropped", "2026-07-08T08:50:00Z", { status: "cancelled" }),
          ],
          edges: [
            ...edges,
            { kind: "parent", from_id: "child-free", to_id: "root" },
            { kind: "parent", from_id: "child-dropped", to_id: "root" },
          ],
          readyItemIds: ["child-free"],
        })}
        canManage={false}
        onRefresh={() => {}}
      />,
    );
    const ready = () => view.getByTestId("workgraph-glance:ready").querySelector(".cc-figure__value")?.textContent?.trim();
    // The menu closes or stays open as it likes: it is opened when the entry is not there.
    const entry = (id: string) => {
      if (view.queryByTestId(id) === null) fireEvent.click(view.getByTestId("workgraph-menu"));
      return view.getByTestId(id);
    };
    const set = (id: string, wanted: boolean) => {
      if ((entry(id).getAttribute("aria-checked") === "true") !== wanted) fireEvent.click(entry(id));
      expect(entry(id).getAttribute("aria-checked")).toBe(String(wanted));
    };
    // Finished items (the cancelled one here) are shown or hidden from the
    // filter row, not from the menu.
    const showFinished = (wanted: boolean) => {
      const button = () => view.getByTestId("workgraph-show-finished");
      if ((button().getAttribute("aria-pressed") === "true") !== wanted) fireEvent.click(button());
      expect(button().getAttribute("aria-pressed")).toBe(String(wanted));
    };
    const blocksEdges = () => Array.from(view.container.querySelectorAll('[data-testid="workgraph-graph-edge"]'))
      .filter((edge) => edge.getAttribute("data-relation") === "blocks").length;

    // The outline, as the panel opens.
    expect(ready()).toBe("1");
    // The Graph, every filter at rest (an earlier row may have left one set).
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    showFinished(false);
    set("workgraph-menu:links-blocks", true);
    expect(nodeIds(view.container).includes("child-dropped")).toBe(false);
    expect(nodeIds(view.container).includes("child-done")).toBe(false);
    expect(blocksEdges() > 0).toBe(true);
    expect(ready()).toBe("1");

    // Each filter changes what is drawn and leaves the figure alone.
    showFinished(true);
    expect(nodeIds(view.container).includes("child-dropped")).toBe(true);
    expect(nodeIds(view.container).includes("child-done")).toBe(true);
    expect(ready()).toBe("1");
    set("workgraph-menu:links-blocks", false);
    expect(blocksEdges()).toBe(0);
    expect(ready()).toBe("1");
    // Back in the outline with both set.
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
    expect(ready()).toBe("1");

    // The panel remembers its filters between mounts: leave them at rest.
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    showFinished(false);
    set("workgraph-menu:links-blocks", true);
    expect(ready()).toBe("1");
  });
});
