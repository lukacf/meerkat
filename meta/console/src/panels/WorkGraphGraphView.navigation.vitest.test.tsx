import { fireEvent, render, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { WorkGraphWireEdge, WorkGraphWireItem } from "../types";
import { WorkGraphGraphView } from "./WorkGraphGraphView";

// The Graph a person can find their way in: links between goals drawn on
// demand, a focus on one item's dependencies, a wheel that scrolls and a
// Fit that shows the whole picture.

function item(id: string, minute: number, overrides: Partial<WorkGraphWireItem> = {}): WorkGraphWireItem {
  const at = new Date(Date.parse("2026-11-18T09:00:00Z") + minute * 60_000).toISOString();
  return { id, title: id, status: "open", revision: 1, created_at: at, updated_at: at, ...overrides } as WorkGraphWireItem;
}
const parent = (child: string, of: string): WorkGraphWireEdge => ({ kind: "parent", from_id: child, to_id: of });
const blocks = (from: string, to: string): WorkGraphWireEdge => ({ kind: "blocks", from_id: from, to_id: to });

// Two goals; a blocks b inside the first, b blocks c in the second, c blocks d.
const items = [
  item("g1", 0, { title: "First goal" }),
  item("a", 1, { title: "Alpha" }),
  item("b", 2, { title: "Beta" }),
  item("side", 3, { title: "Side job" }),
  item("g2", 4, { title: "Second goal" }),
  item("c", 5, { title: "Gamma" }),
  item("d", 6, { title: "Delta" }),
];
const edges = [
  parent("a", "g1"), parent("b", "g1"), parent("side", "g1"), parent("c", "g2"), parent("d", "g2"),
  blocks("a", "b"), blocks("b", "c"), blocks("c", "d"),
];

function sizeTheCanvas(width = 900, height = 520) {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({
    x: 0, y: 0, top: 0, left: 0, right: width, bottom: height, width, height, toJSON: () => ({}),
  } as DOMRect);
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(width);
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(height);
}

beforeEach(() => {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
});
afterEach(() => vi.restoreAllMocks());

const nodeIds = (root: HTMLElement) =>
  Array.from(root.querySelectorAll('[data-testid="workgraph-graph-node"]')).map((node) => node.getAttribute("data-item-id")!).sort();
const edgeKinds = (root: HTMLElement) =>
  Array.from(root.querySelectorAll('[data-testid="workgraph-graph-edge"]')).length;
const node = (root: HTMLElement, id: string) =>
  Array.from(root.querySelectorAll('[data-testid="workgraph-graph-node"]')).find((element) => element.getAttribute("data-item-id") === id)!;
const transformOf = (view: ReturnType<typeof render>) => view.getByTestId("workgraph-graph-viewport").getAttribute("transform") ?? "";
const scaleOf = (transform: string) => Number(/scale\(([\d.]+)\)/.exec(transform)?.[1] ?? "1");
const shiftOf = (transform: string) => /translate\(([-\d.]+)[ ,]+([-\d.]+)\)/.exec(transform)?.slice(1, 3).map(Number) ?? [0, 0];

describe("WorkGraphGraphView links between goals", () => {
  it("draws a link between goals only for the selected item, and counts it on the cards until then", () => {
    const view = render(<WorkGraphGraphView items={items} edges={edges} attention={[]} />);
    // Inside a goal: a to b, c to d. Between goals: b to c, left out.
    expect(edgeKinds(view.container)).toBe(2);
    expect(node(view.container, "b").querySelector(".workgraph-graph__node-links")?.textContent).toBe("1");
    expect(node(view.container, "c").querySelector(".workgraph-graph__node-links")?.textContent).toBe("1");
    expect(node(view.container, "a").querySelector(".workgraph-graph__node-links")).toBeNull();
    view.rerender(<WorkGraphGraphView items={items} edges={edges} attention={[]} selectedId="c" />);
    expect(edgeKinds(view.container)).toBe(3);
    expect(node(view.container, "c").querySelector(".workgraph-graph__node-links")).toBeNull();
  });

  it("keeps the cross-goal count off small labels and the loose frame title readable at low zoom", async () => {
    sizeTheCanvas(1100, 780);
    const view = render(<WorkGraphGraphView items={[...items, item("loose", 7)]} edges={edges} attention={[]} />);
    const frame = view.getByTestId("workgraph-graph-frame");
    const linked = () => node(view.container, "b");
    for (let i = 0; i < 3; i++) fireEvent.wheel(frame, { ctrlKey: true, deltaY: 100, clientX: 40, clientY: 40 });
    await waitFor(() => expect(linked().querySelector(".workgraph-graph__node-link-dot")).not.toBeNull());
    expect(linked().querySelector(".workgraph-graph__node-links")).toBeNull();
    expect(linked().getAttribute("aria-label")).toContain("1 link to other goals");
    const heading = frame.querySelector(".cc-viz-frame__label");
    expect(heading?.textContent).toContain("OTHER WORK");
    expect(scaleOf(heading?.getAttribute("transform") ?? "")).toBeGreaterThan(1);
    fireEvent.click(view.getByTestId("workgraph-graph-zoom:reset"));
    await waitFor(() => expect(linked().querySelector(".workgraph-graph__node-links")?.textContent).toBe("1"));
  });

  it("draws every link when asked to", () => {
    const view = render(<WorkGraphGraphView items={items} edges={edges} attention={[]} crossFrameLinks="all" />);
    expect(edgeKinds(view.container)).toBe(3);
  });
});

describe("WorkGraphGraphView focus", () => {
  it("draws one item with all that blocks it and all it blocks, and leads back to all work", () => {
    const onFocus = vi.fn();
    const view = render(<WorkGraphGraphView items={items} edges={edges} attention={[]} focusId="c" onFocus={onFocus} />);
    expect(nodeIds(view.container)).toEqual(["a", "b", "c", "d"]);
    expect(edgeKinds(view.container)).toBe(3);
    expect(view.container.querySelectorAll(".cc-viz-frame").length).toBe(0);
    const bar = view.getByTestId("workgraph-focus");
    expect(bar.textContent?.includes("Gamma")).toBe(true);
    expect(bar.textContent?.includes("2 before it")).toBe(true);
    expect(bar.textContent?.includes("1 after it")).toBe(true);
    fireEvent.click(view.getByTestId("workgraph-focus-exit"));
    expect(onFocus.mock.calls).toEqual([[null]]);
  });

  it("offers the focus from the drawer of an item that has dependencies, and not otherwise", () => {
    const onFocus = vi.fn();
    const view = render(<WorkGraphGraphView items={items} edges={edges} attention={[]} selectedId="b" onFocus={onFocus} />);
    fireEvent.click(view.getByTestId("workgraph-focus-item"));
    expect(onFocus.mock.calls).toEqual([["b"]]);
    view.rerender(<WorkGraphGraphView items={items} edges={edges} attention={[]} selectedId="side" onFocus={onFocus} />);
    expect(view.queryByTestId("workgraph-focus-item")).toBeNull();
  });

  it("goes back to all work when the focused item is no longer in the ledger", () => {
    const view = render(<WorkGraphGraphView items={items} edges={edges} attention={[]} focusId="gone" />);
    expect(view.queryByTestId("workgraph-focus")).toBeNull();
    expect(nodeIds(view.container)).toEqual(["a", "b", "c", "d", "g1", "g2", "side"]);
  });
});

describe("WorkGraphGraphView movement", () => {
  it("keeps offscreen items reachable and resets a long scroll on a new filter only", () => {
    sizeTheCanvas(840, 420);
    const many = [item("goal", 0), ...Array.from({ length: 170 }, (_, i) => item("task-" + (i + 1), i + 1))];
    const under = many.slice(1).map(entry => parent(entry.id!, "goal"));
    const props = { items: many, edges: under, attention: [] };
    const view = render(<WorkGraphGraphView {...props} filterKey="open" />);
    const frame = view.getByTestId("workgraph-graph-frame");
    expect(nodeIds(view.container)).toHaveLength(171);
    expect(view.container.querySelectorAll(".cc-viz-glyph--card").length).toBeLessThan(80);
    const last = node(view.container, "task-170");
    expect(last.getAttribute("aria-label")).toContain("task-170");
    expect(last.getAttribute("role")).toBe("button");
    expect(last.childElementCount).toBe(0);
    fireEvent.focus(last);
    expect(last.querySelector(".cc-viz-card")).not.toBeNull();
    fireEvent.wheel(frame, { deltaY: 200000, clientX: 300, clientY: 200 });
    const far = transformOf(view);
    expect(shiftOf(far)[1]).toBeLessThan(-500);
    expect(shiftOf(far)[1]).toBeGreaterThan(-20000);
    view.rerender(<WorkGraphGraphView {...props} items={[...many]} filterKey="open" />);
    expect(transformOf(view)).toBe(far);
    view.rerender(<WorkGraphGraphView items={many.slice(0, 3)} edges={under.slice(0, 2)} attention={[]} filterKey="task" />);
    expect(Math.abs(shiftOf(transformOf(view))[1])).toBeLessThan(100);
    expect(view.container.querySelectorAll(".cc-viz-glyph--card")).toHaveLength(3);
  });

  it("rewraps a long grid after zoom settles and keeps the pointed row in sight", async () => {
    sizeTheCanvas(1040, 420);
    const many = Array.from({ length: 200 }, (_, i) => item("task-" + i, i));
    const view = render(<WorkGraphGraphView items={many} edges={[]} attention={[]} />);
    const frame = view.getByTestId("workgraph-graph-frame");
    const cells = () => Array.from(frame.querySelectorAll('[data-testid="workgraph-graph-node"]'));
    const center = (cell: Element) => shiftOf(cell.getAttribute("transform") ?? "");
    const columns = () => new Set(cells().map(cell => center(cell)[0])).size;
    const initial = columns();
    expect(initial).toBe(4);
    fireEvent.wheel(frame, { deltaY: 1050 });
    const [left, top] = shiftOf(transformOf(view));
    const pointed = cells().find(cell => {
      const [x, y] = center(cell);
      return x + left > 400 && y + top > 145 && y + top < 240;
    })!;
    const [x, y] = center(pointed);
    fireEvent.wheel(frame, { ctrlKey: true, deltaY: 100, clientX: x + left, clientY: y + top });
    expect(columns()).toBe(initial);
    await waitFor(() => expect(columns()).toBeGreaterThan(initial));
    const current = transformOf(view);
    expect(shiftOf(current)[1] + center(pointed)[1] * scaleOf(current)).toBeCloseTo(y + top, 0);
    expect(pointed.querySelector(".cc-viz-card")).not.toBeNull();
    fireEvent.click(view.getByTestId("workgraph-graph-zoom:reset"));
    await waitFor(() => expect(columns()).toBe(initial));
    expect(scaleOf(transformOf(view))).toBe(1);
  });

  it("tabs into the visible rows, pages between cards and reaches a partial last row", () => {
    sizeTheCanvas(1040, 420);
    const many = [item("goal", 0), ...Array.from({ length: 198 }, (_, i) => item("task-" + i, i + 1))];
    const view = render(<WorkGraphGraphView items={many} edges={[parent("task-0", "goal")]} attention={[]} />);
    const frame = view.getByTestId("workgraph-graph-frame");
    const cells = view.getAllByTestId("workgraph-graph-node");
    const y = (cell: Element) => shiftOf(cell.getAttribute("transform") ?? "")[1];
    const tab = () => cells.find(cell => cell.getAttribute("tabindex") === "0")!;
    const press = (key: string) => {
      fireEvent.keyDown(tab(), { key });
      expect(tab()).toHaveFocus();
      const top = y(tab()) + shiftOf(transformOf(view))[1];
      expect(top).toBeGreaterThan(0);
      expect(top).toBeLessThan(420);
      return tab();
    };
    const first = node(view.container, "goal");
    expect(tab()).toBe(first);
    const page = press("PageDown");
    expect(y(page) - y(first)).toBeGreaterThan(250);
    expect(y(press("PageDown")) - y(page)).toBeGreaterThan(250);
    expect(press("PageUp")).toBe(page);
    const last = press("End");
    expect(y(last)).toBe(Math.max(...cells.map(y)));
    expect(press("Home")).toBe(first);
    fireEvent.blur(first);
    fireEvent.wheel(frame, { deltaY: 20000 });
    expect(tab()).not.toBe(first);
    expect(tab().querySelector(".cc-viz-card")).not.toBeNull();
    expect(cells.filter(cell => cell.tabIndex === 0)).toHaveLength(1);
  });

  it("pages horizontally along a long chain without losing arrow navigation", () => {
    sizeTheCanvas(900, 420);
    const tasks = Array.from({ length: 80 }, (_, i) => item("task-" + i, i));
    const links = tasks.slice(1).map((current, i) => blocks(tasks[i]!.id!, current.id!));
    const view = render(<WorkGraphGraphView items={tasks} edges={links} attention={[]} />);
    fireEvent.keyDown(node(view.container, "task-0"), { key: "PageDown" });
    expect(node(view.container, "task-3")).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect(node(view.container, "task-4")).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "PageUp" });
    expect(node(view.container, "task-1")).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "End" });
    expect(node(view.container, "task-79")).toHaveFocus();
  });

  it("continues sideways when a chain is the last row below other goals", () => {
    sizeTheCanvas(900, 260);
    const tasks = Array.from({ length: 64 }, (_, i) => item("task-" + i, i));
    const links = tasks.slice(1).map((current, i) => blocks(tasks[i]!.id!, current.id!));
    const view = render(<WorkGraphGraphView items={[...items, ...tasks]} edges={[...edges, ...links]} attention={[]} />);
    expect(view.getByLabelText("Scroll graph vertically")).toBeTruthy();
    fireEvent.keyDown(node(view.container, "task-0"), { key: "PageDown" });
    expect(node(view.container, "task-3")).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "PageUp", shiftKey: true });
    expect(node(view.container, "task-0")).toHaveFocus();
  });

  it("scrolls on a plain wheel and zooms with Ctrl held", () => {
    sizeTheCanvas();
    const view = render(<WorkGraphGraphView items={items} edges={edges} attention={[]} />);
    const frame = view.getByTestId("workgraph-graph-frame");
    const start = transformOf(view);
    fireEvent.wheel(frame, { deltaY: 120, clientX: 300, clientY: 200 });
    const scrolled = transformOf(view);
    expect(scaleOf(scrolled)).toBe(scaleOf(start));
    expect(shiftOf(scrolled)[1]).toBe(shiftOf(start)[1] - 120);
    expect(shiftOf(scrolled)[0]).toBe(shiftOf(start)[0]);
    fireEvent.wheel(frame, { deltaY: -120, clientX: 300, clientY: 200, ctrlKey: true });
    expect(scaleOf(transformOf(view)) > scaleOf(scrolled)).toBe(true);
  });

  it("only highlights a chain on pointer movement and clears the tip while scrolling", () => {
    sizeTheCanvas(800, 360);
    const tasks = Array.from({ length: 60 }, (_, i) => item("task-" + i, i));
    const links = [blocks("task-0", "task-1"), blocks("task-1", "task-2")];
    const view = render(<WorkGraphGraphView items={tasks} edges={links} attention={[]} />);
    const frame = view.getByTestId("workgraph-graph-frame");
    const independent = node(view.container, "task-3");
    fireEvent.pointerOver(independent);
    expect(view.queryByRole("tooltip")).toBeNull();
    fireEvent.pointerMove(independent);
    expect(view.getByRole("tooltip").textContent).toContain("task-3");
    expect(frame.hasAttribute("data-hovering")).toBe(false);
    fireEvent.pointerMove(node(view.container, "task-1"));
    expect(view.getByRole("tooltip").textContent).toContain("task-1");
    expect(frame.hasAttribute("data-hovering")).toBe(true);
    for (const id of ["task-0", "task-1", "task-2"]) expect(node(view.container, id).classList.contains("is-lit")).toBe(true);
    expect(independent.classList.contains("is-lit")).toBe(false);
    fireEvent.wheel(frame, { deltaY: 120 });
    expect(view.queryByRole("tooltip")).toBeNull();
    expect(frame.hasAttribute("data-hovering")).toBe(false);
  });

  it("uses readable type for large card maps, with a second title line in comfortable density", () => {
    sizeTheCanvas(400, 360);
    const tasks = Array.from({ length: 64 }, (_, i) =>
      item("task-" + i, i, { title: "Review regional allocation and delivery schedules for September · #" + i }));
    const props = { items: tasks, edges: [], attention: [] };
    const view = render(<WorkGraphGraphView {...props} />);
    const card = () => node(view.container, "task-0");
    expect(scaleOf(transformOf(view))).toBe(1);
    expect(card().querySelector(".cc-viz-card__title tspan")?.textContent).toContain("#0");
    expect(card().querySelector(".cc-viz-card__meta")).not.toBeNull();
    expect(view.queryByLabelText("Scroll graph horizontally")).toBeNull();
    const [x, y] = shiftOf(transformOf(view));
    fireEvent.wheel(view.getByTestId("workgraph-graph-frame"), { deltaY: 52, deltaX: 4 });
    expect(shiftOf(transformOf(view))).toEqual([x, y - 52]);
    fireEvent.wheel(view.getByTestId("workgraph-graph-frame"), { deltaY: -52 });
    view.rerender(<WorkGraphGraphView {...props} density="compact" />);
    expect(card().querySelector(".cc-viz-card__title tspan")).toBeNull();
    expect(card().querySelector(".cc-viz-card__title")?.textContent).toContain("#0");
  });

  it("follows a wide chain with a plain wheel and synchronizes the scroll control in both directions", () => {
    sizeTheCanvas(900, 520);
    const tasks = Array.from({ length: 60 }, (_, i) => item("task-" + i, i));
    const links = tasks.slice(1).map((current, i) => blocks(tasks[i]!.id!, current.id!));
    const view = render(<WorkGraphGraphView items={tasks} edges={links} attention={[]} />);
    const frame = view.getByTestId("workgraph-graph-frame");
    const rail = view.getByLabelText("Scroll graph horizontally") as HTMLInputElement;
    expect(view.queryByLabelText("Scroll graph vertically")).toBeNull();
    const [x, y] = shiftOf(transformOf(view));
    fireEvent.wheel(frame, { deltaY: 165, deltaX: 2 });
    expect(shiftOf(transformOf(view))).toEqual([x - 165, y]);
    expect(rail.valueAsNumber).toBe(165);
    fireEvent.keyDown(rail, { key: "PageDown" });
    expect(rail.valueAsNumber).toBe(165 + 765);
    fireEvent.change(rail, { target: { value: rail.max } });
    expect(shiftOf(transformOf(view))[0]).toBeCloseTo(x - Number(rail.max));
    fireEvent.wheel(frame, { deltaY: 20_000 });
    expect(rail.valueAsNumber).toBe(Number(rail.max));
    fireEvent.wheel(rail, { deltaY: -120 });
    expect(rail.valueAsNumber).toBe(Number(rail.max) - 120);
    view.rerender(<WorkGraphGraphView items={tasks.slice(0, 3)} edges={[]} attention={[]} filterKey="few" />);
    expect(view.queryByLabelText("Scroll graph horizontally")).toBeNull();
  });

  it("keeps the two axes independent when a grid overflows in both directions", () => {
    sizeTheCanvas(650, 310);
    const tasks = Array.from({ length: 80 }, (_, i) => item("task-" + i, i));
    const chain = tasks.slice(1, 21).map((current, i) => blocks(tasks[i]!.id!, current.id!));
    const view = render(<WorkGraphGraphView items={tasks} edges={chain} attention={[]} />);
    const vertical = view.getByLabelText("Scroll graph vertically") as HTMLInputElement;
    const horizontal = view.getByLabelText("Scroll graph horizontally") as HTMLInputElement;
    const frame = view.getByTestId("workgraph-graph-frame");
    fireEvent.wheel(frame, { deltaY: 110 });
    expect(vertical.valueAsNumber).toBe(110);
    expect(horizontal.valueAsNumber).toBe(0);
    fireEvent.wheel(frame, { deltaY: 150, shiftKey: true });
    expect(vertical.valueAsNumber).toBe(110);
    expect(horizontal.valueAsNumber).toBe(150);
    fireEvent.keyDown(vertical, { key: "ArrowUp" });
    expect(vertical.valueAsNumber).toBe(62);
    expect(horizontal.valueAsNumber).toBe(150);
  });

  it("measures medium graphs and only groups the one that cannot fit legibly", () => {
    sizeTheCanvas(1024, 540);
    const tasks = Array.from({ length: 14 }, (_, i) => item("task-" + i, i));
    const visible = new Set(tasks.map(task => task.id!));
    const props = { items: tasks, visible, attention: [] };
    const chain = tasks.slice(1).map((current, i) => blocks(tasks[i]!.id!, current.id!));
    const view = render(<WorkGraphGraphView {...props} filterKey="loose" edges={[]} />);
    expect(nodeIds(view.container)).toHaveLength(tasks.length);
    fireEvent.click(view.getByTestId("workgraph-graph-fit"));
    expect(scaleOf(transformOf(view))).toBeGreaterThanOrEqual(0.8);

    // Updating the data keeps our current view. An explicit fit accounts
    // for the new shape, even though the number of items stayed the same.
    view.rerender(<WorkGraphGraphView {...props} filterKey="loose" edges={chain} />);
    expect(nodeIds(view.container)).toHaveLength(tasks.length);
    fireEvent.click(view.getByTestId("workgraph-graph-fit"));
    expect(view.getByTestId("workgraph-overview")).toBeTruthy();
    fireEvent.click(view.getByTestId("workgraph-show-diagram"));
    expect(scaleOf(transformOf(view))).toBeGreaterThanOrEqual(0.85);
    view.unmount();

    const opened = render(<WorkGraphGraphView {...props} edges={chain} />);
    expect(opened.getByTestId("workgraph-overview")).toBeTruthy();
    expect(opened.queryByTestId("workgraph-graph")).toBeNull();
  });

  it("browses work outside a short chain without repeating its endpoints or moving the trace", () => {
    sizeTheCanvas(1024, 540);
    const tasks = Array.from({ length: 200 }, (_, i) => item("task-" + i, i));
    const edges = tasks.slice(1, 5).map((current, i) => blocks(tasks[i]!.id!, current.id!));
    const visible = new Set(tasks.map(task => task.id!));
    const view = render(<WorkGraphGraphView items={tasks} visible={visible} edges={edges} attention={[]} />);
    const overview = view.getByTestId("workgraph-overview");
    const outside = () => [...overview.querySelectorAll('[data-section="outside"] [data-item-id]')]
      .map(node => node.getAttribute("data-item-id"));
    const center = view.getByTestId("workgraph-trace-center");
    expect(outside()).toEqual(tasks.slice(5, 17).map(task => task.id));
    fireEvent.change(view.getByLabelText("Select range of items outside these links"), { target: { value: "16" } });
    expect(outside()).toEqual(["task-197", "task-198", "task-199"]);
    expect(view.getByTestId("workgraph-trace-center")).toBe(center);
  });

  it("draws just the group being read and restores its page, position and focus", () => {
    sizeTheCanvas(860, 400);
    const tasks = Array.from({ length: 60 }, (_, i) => item("task-" + i, i));
    const under = tasks.slice(1, 50).map(task => parent(task.id!, tasks[0]!.id!));
    const visible = new Set(tasks.map(task => task.id!));
    const view = render(<WorkGraphGraphView items={tasks} visible={visible} edges={under} attention={[]} />);
    const overview = view.getByTestId("workgraph-overview");
    const goal = () => overview.querySelector<HTMLButtonElement>('[data-group="goal:task-0"]')!;
    fireEvent.click(goal());
    fireEvent.click(view.getByLabelText("Next group items"));
    const first = () => overview.querySelector("[data-item-id]")?.getAttribute("data-item-id");
    const here = first();
    expect(here).toBeTruthy();
    overview.scrollTop = 90;
    fireEvent.click(view.getByTestId("workgraph-show-diagram"));
    expect(view.getByTestId("workgraph-card-group").textContent).toContain("50 items");
    expect(nodeIds(view.container)).toEqual(tasks.slice(0, 50).map(task => task.id!).sort());
    expect(first()).toBeUndefined();
    expect(document.activeElement).toBe(view.getByTestId("workgraph-show-overview"));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(first()).toBe(here);
    expect(overview.scrollTop).toBe(90);
    expect(document.activeElement).toBe(view.getByTestId("workgraph-show-diagram"));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(document.activeElement).toBe(goal());
  });

  it("carries later tasks and both filtered frame titles to the same range of cards", () => {
    sizeTheCanvas(900, 400);
    const tasks = Array.from({ length: 520 }, (_, i) => item("task-" + i, i));
    const nested = [item("project", -2), item("section", -1), ...tasks];
    const under = [parent("section", "project"), ...tasks.map(task => parent(task.id!, "section"))];
    const visible = new Set(nested.map(task => task.id!));
    const context = new Set(["project", "section"]);
    const view = render(<WorkGraphGraphView items={nested} visible={visible} context={context} edges={under} attention={[]} />);
    const overview = view.getByTestId("workgraph-overview");
    fireEvent.click(overview.querySelector<HTMLButtonElement>('[data-group="goal:project"]')!);
    fireEvent.change(view.getByLabelText("Select range of group items"), { target: { value: "21" } });
    const reading = [...overview.querySelectorAll("[data-item-id]")].map(node => node.getAttribute("data-item-id"));
    expect(reading).toHaveLength(16);
    fireEvent.click(view.getByTestId("workgraph-show-diagram"));
    const ranges = view.getByLabelText("Select range of cards in this group") as HTMLSelectElement;
    expect(ranges.value).toBe("4");
    const last = nodeIds(view.container);
    expect(last).toHaveLength(42);
    expect(last).toEqual(expect.arrayContaining(["project", "section", ...reading]));
    fireEvent.change(ranges, { target: { value: "0" } });
    const first = nodeIds(view.container);
    expect(first).toHaveLength(122);
    expect(first.filter(id => last.includes(id))).toEqual(["project", "section"]);
    fireEvent.click(view.getByTestId("workgraph-show-overview"));
    expect((view.getByLabelText("Select range of group items") as HTMLSelectElement).value).toBe("21");
  });

  it("rechecks the holder on refresh and leaves the group when it disappears or the filter changes", () => {
    sizeTheCanvas();
    const tasks = (count: number) => Array.from({ length: 40 }, (_, i) => item("job-" + i, i, {
      owner: { key: { kind: "identity", id: i < count ? "office" : "travel" }, display_name: i < count ? "Office" : "Travel" },
    }));
    const props = { visible: new Set(tasks(20).map(task => task.id!)), edges: [], attention: [] };
    const view = render(<WorkGraphGraphView {...props} items={tasks(20)} />);
    const open = () => {
      fireEvent.click(view.getByRole("button", { name: /^Open Office,/ }));
      fireEvent.click(view.getByTestId("workgraph-show-diagram"));
    };
    open();
    expect(nodeIds(view.container)).toHaveLength(20);
    view.rerender(<WorkGraphGraphView {...props} items={tasks(2)} />);
    expect(nodeIds(view.container)).toEqual(["job-0", "job-1"]);
    view.rerender(<WorkGraphGraphView {...props} items={tasks(0)} />);
    expect(view.queryByTestId("workgraph-card-group")).toBeNull();
    expect(nodeIds(view.container)).toHaveLength(40);
    view.rerender(<WorkGraphGraphView {...props} items={tasks(20)} />);
    expect(nodeIds(view.container)).toHaveLength(40);
    fireEvent.click(view.getByTestId("workgraph-show-overview"));
    open();
    fireEvent.click(view.getByTestId("workgraph-all-cards"));
    expect(nodeIds(view.container)).toHaveLength(40);
    fireEvent.click(view.getByTestId("workgraph-show-overview"));
    fireEvent.click(view.getByTestId("workgraph-show-diagram"));
    expect(nodeIds(view.container)).toHaveLength(20);
    view.rerender(<WorkGraphGraphView {...props} items={tasks(20)} filterKey="different" />);
    expect(nodeIds(view.container)).toHaveLength(40);
    expect(view.queryByTestId("workgraph-card-group")).toBeNull();
  });

  it("puts real work under a lone goal and keeps its open cards at reading size", () => {
    sizeTheCanvas(560, 260);
    const many = [item("goal", 0), ...Array.from({ length: 25 }, (_, i) => item("task-" + i, i + 1))];
    const visible = new Set(many.map(task => task.id!));
    const under = many.slice(1).map(task => parent(task.id!, "goal"));
    const view = render(<WorkGraphGraphView items={many} visible={visible} edges={under} attention={[]} />);
    expect(view.getByTestId("workgraph-overview").querySelectorAll(".work-map__item")).toHaveLength(5);
    fireEvent.click(view.getByTestId("workgraph-show-diagram"));
    fireEvent.keyDown(node(view.container, "goal"), { key: "Enter" });
    expect(scaleOf(transformOf(view))).toBeGreaterThanOrEqual(0.85);
  });

  it("fits the whole picture, however tall, when Fit is pressed", () => {
    sizeTheCanvas(900, 520);
    const many = [item("goal", 0), ...Array.from({ length: 60 }, (_, index) => item(`i${index}`, index + 1))];
    const under = many.slice(1).map((entry) => parent(entry.id!, "goal"));
    const view = render(<WorkGraphGraphView items={many} edges={under} attention={[]} />);
    // The picture opens at a scale a person can read, from its top.
    expect(scaleOf(transformOf(view)) >= 0.85).toBe(true);
    fireEvent.click(view.getByTestId("workgraph-graph-fit"));
    const fitted = scaleOf(transformOf(view));
    expect(fitted < 0.85).toBe(true);
    expect(fitted >= 0.25).toBe(true);
    // A refresh keeps the view the person chose.
    const kept = transformOf(view);
    view.rerender(<WorkGraphGraphView items={[...many, item("late", 200)]} edges={[...under, parent("late", "goal")]} attention={[]} />);
    expect(transformOf(view)).toBe(kept);
  });
});
