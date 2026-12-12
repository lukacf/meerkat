import React from "react";
import { fireEvent, render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { WorkGraphLinks } from "./WorkGraphLinks";
import { buildWorkGraphModel } from "../lib/workgraph-layout";
import { buildWorkGraphOverview } from "../lib/workgraph-overview";
import type { WorkGraphWireEdge, WorkGraphWireItem } from "../types";

function graph(shape: "chain" | "hub") {
  const items = Array.from({ length: 1_000 }, (_, i): WorkGraphWireItem => ({
    id: String(i + 1), title: "Work " + (i + 1), status: "in_progress", revision: 1,
    created_at: new Date(i * 60000).toISOString(),
  }));
  const edges = items.slice(1).map((item, i): WorkGraphWireEdge => ({
    kind: "blocks", from_id: items[shape === "hub" ? 0 : i]!.id, to_id: item.id,
  }));
  const model = buildWorkGraphModel({ items, edges });
  const { links, critical } = buildWorkGraphOverview(model, new Set(model.order), undefined, []);
  const ui = (rows = links) => (
    <WorkGraphLinks model={model} links={rows} critical={critical} highlightCriticalPath
      card={item => <button className="work-map__item">{item.title}</button>} />
  );
  const view = render(ui());
  const center = () => view.getByTestId("workgraph-trace-center").textContent;
  const neighbors = () => view.getAllByTestId("workgraph-trace-link").map(row => row.getAttribute("data-neighbor-id"));
  return { view, ui, center, neighbors, links };
}

describe("tracing linked work", () => {
  it("follows a long chain by step or neighbor without drawing the whole path", () => {
    const { view, center, neighbors, ui, links } = graph("chain");
    const slider = view.getByRole("slider");
    fireEvent.change(slider, { target: { value: "500" } });
    expect(center()).toBe("Work 500");
    expect(neighbors()).toEqual(["499", "501"]);
    fireEvent.click(view.getByRole("button", { name: "Trace from Work 501" }));
    expect(center()).toBe("Work 501");
    expect(document.activeElement?.textContent).toBe("Work 501");
    fireEvent.click(view.getByTestId("workgraph-trace-back"));
    expect(center()).toBe("Work 500");
    const jump = view.getByLabelText("Jump to step");
    fireEvent.change(jump, { target: { value: "1000" } });
    fireEvent.keyDown(jump, { key: "Enter" });
    expect(center()).toBe("Work 1000");
    expect(neighbors()).toEqual(["999"]);
    // No invented path across missing links, even if both endpoints remain.
    view.rerender(ui(links.slice(1)));
    expect(view.queryByRole("slider")).toBeNull();
    expect(center()).toBe("Work 1000");
    view.rerender(ui(links.slice(0, 7)));
    expect(center()).toBe("Work 2");
    expect(neighbors()).toEqual(["1", "3"]);
  });

  it("loads three neighbors at a time for a large fan and jumps without hundreds of options", () => {
    const { center, view, neighbors } = graph("hub");
    expect(center()).toBe("Work 1");
    expect(neighbors()).toEqual(["2", "3", "4"]);
    const field = view.getByLabelText("Page of outgoing links");
    fireEvent.change(field, { target: { value: "333" } });
    fireEvent.keyDown(field, { key: "Enter" });
    expect(neighbors()).toEqual(["998", "999", "1000"]);
    fireEvent.change(field, { target: { value: "100" } });
    fireEvent.keyDown(field, { key: "Escape" });
    expect((field as HTMLInputElement).value).toBe("333");
    fireEvent.click(view.getByLabelText("Previous outgoing links"));
    expect(neighbors()).toEqual(["995", "996", "997"]);
    fireEvent.click(view.getByRole("button", { name: "Trace from Work 996" }));
    expect(center()).toBe("Work 996");
    fireEvent.click(view.getByTestId("workgraph-trace-back"));
    expect(neighbors()).toEqual(["995", "996", "997"]);
    fireEvent.click(view.getByRole("button", { name: "List" }));
    expect(view.getAllByTestId("workgraph-overview-link")).toHaveLength(6);
    expect(view.container.querySelectorAll("option")).toHaveLength(0);
  });
});
