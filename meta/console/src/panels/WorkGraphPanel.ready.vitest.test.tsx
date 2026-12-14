import React from "react";
import { fireEvent, render } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";

import type { WorkGraphWireItem } from "../types";
import { WorkGraphPanel, __workGraphPanelTest } from "./WorkGraphPanel";
import type { WorkGraphPanelData } from "./WorkGraphPanel";

const AT = "2026-11-18T09:00:00Z";
const READY_TITLE = "Counts loaded items that the runtime reports as ready and for which the snapshot records no blockers. Panel filters do not change this count.";

function item(id: string, overrides: Partial<WorkGraphWireItem> = {}): WorkGraphWireItem {
  return { id, title: id, status: "open", revision: 1, created_at: AT, updated_at: AT, ...overrides };
}

function data(overrides: Partial<WorkGraphPanelData> = {}): WorkGraphPanelData {
  return {
    items: [item("free")],
    edges: [],
    attention: [],
    events: [],
    capturedAt: AT,
    readyItemIds: ["free"],
    unavailable: false,
    denied: false,
    error: null,
    ...overrides,
  };
}

function panel(snapshot: WorkGraphPanelData) {
  return render(<WorkGraphPanel data={snapshot} canManage={false} onRefresh={() => {}} />);
}

function readyValue(view: ReturnType<typeof panel>): string | null | undefined {
  return view.getByTestId("workgraph-glance:ready").querySelector(".cc-figure__value")?.textContent;
}

describe("WorkGraph Ready figure in the rendered panel", () => {
  beforeEach(() => {
    window.localStorage.clear();
    __workGraphPanelTest.resetPageMemory();
  });

  it("includes expired claims in both the Ready count and its filter", () => {
    const items = Array.from({ length: 200 }, (_, i) => item(`work-${i}`, {
      status: i < 191 ? "in_progress" : i === 191 ? "blocked" : "open",
    }));
    const ids = [7, 8, 192, 193, 194, 195, 196, 197, 198].map(i => `work-${i}`);
    const view = panel(data({ items, readyItemIds: ids }));
    expect(readyValue(view)).toBe("9");
    expect(view.getByTestId("workgraph-glance:ready").textContent).toContain("7 open · 2 to reclaim");
    const chip = view.getByTestId("workgraph-filter:ready");
    expect(chip.textContent).toBe("Ready9");
    fireEvent.click(chip);
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
    const rows = view.container.querySelectorAll(".workgraph-row");
    expect(rows.length).toBe(9);
    expect(view.getByTestId("workgraph-panel-item:work-7").textContent).toContain("Ready to reclaim");
    expect(view.getByTestId("workgraph-filter:in_progress").textContent).toBe("In progress191");
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    const visible = Array.from(view.container.querySelectorAll('[data-testid="workgraph-graph-node"]'))
      .map(node => node.getAttribute("data-item-id"));
    expect(visible.sort()).toEqual(ids.sort());
  });

  it("keeps the loaded Ready count when the person changes the graph filter", () => {
    const view = panel(data({
      items: [item("free"), item("cancelled", { status: "cancelled" })],
      // An id outside the loaded snapshot must not inflate the figure.
      readyItemIds: ["free", "not-loaded"],
    }));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:graph"));
    const visibleIds = () => Array.from(view.container.querySelectorAll('[data-testid="workgraph-graph-node"]'))
      .map((element) => element.getAttribute("data-item-id"));
    expect(readyValue(view)).toBe("1");
    expect(view.getByTestId("workgraph-glance:ready").getAttribute("title")).toBe(READY_TITLE);
    const toggle = view.getByTestId("workgraph-show-finished");
    const wasShown = toggle.getAttribute("aria-pressed") === "true";
    expect(visibleIds().includes("cancelled")).toBe(wasShown);
    fireEvent.click(toggle);
    expect(visibleIds().includes("cancelled")).toBe(!wasShown);
    expect(readyValue(view)).toBe("1");
    expect(view.getByTestId("workgraph-glance:ready").getAttribute("title")).toBe(READY_TITLE);
    // The panel keeps its filters for the page: leave them as they were.
    fireEvent.click(view.getByTestId("workgraph-show-finished"));
    fireEvent.click(view.getByTestId("workgraph-view-toggle:tree"));
  });

  it("excludes a runtime-ready item with an unresolved blocker link in the snapshot", () => {
    const view = panel(data({
      items: [item("free"), item("waiting"), item("blocker", { status: "in_progress" })],
      edges: [{ kind: "blocks", from_id: "blocker", to_id: "waiting" }],
      readyItemIds: ["free", "waiting"],
    }));
    expect(readyValue(view)).toBe("1");
    expect(view.getByTestId("workgraph-glance:ready").getAttribute("title")).toBe(READY_TITLE);
  });

  it("counts a runtime-ready item whatever blocker count it stores", () => {
    // The stored count is what the runtime counted when it last checked the
    // item; the ready ids are its word at this read.
    const view = panel(data({
      items: [item("free"), item("counted", { machine_state: { unresolved_blocker_count: 2 } })],
      readyItemIds: ["free", "counted"],
    }));
    expect(readyValue(view)).toBe("2");
    expect(view.getByTestId("workgraph-glance:ready").getAttribute("title")).toBe(READY_TITLE);
  });

  it("omits the runtime hover when the ready set is absent, while an empty set remains an answer", () => {
    const view = panel(data({ readyItemIds: undefined }));
    expect(readyValue(view)).toBe("1");
    expect(view.getByTestId("workgraph-glance:ready").hasAttribute("title")).toBe(false);
    view.rerender(<WorkGraphPanel data={data({ readyItemIds: null })} canManage={false} onRefresh={() => {}} />);
    expect(view.getByTestId("workgraph-glance:ready").hasAttribute("title")).toBe(false);
    view.rerender(<WorkGraphPanel data={data({ readyItemIds: [] })} canManage={false} onRefresh={() => {}} />);
    expect(readyValue(view)).toBe("0");
    expect(view.getByTestId("workgraph-glance:ready").getAttribute("title")).toBe(READY_TITLE);
  });
});
