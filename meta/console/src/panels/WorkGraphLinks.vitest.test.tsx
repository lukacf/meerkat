import React from "react";
import { fireEvent, render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { WorkGraphLinks } from "./WorkGraphLinks";
import { buildWorkGraphModel } from "../lib/workgraph-layout";
import { buildWorkGraphOverview } from "../lib/workgraph-overview";
import type { WorkGraphWireEdge, WorkGraphWireItem } from "../types";

function graph(shape: "chain" | "hub", groups = false, alerts: Record<number, "blocked" | "failed"> = {}) {
  const items = Array.from({ length: 1_000 }, (_, i): WorkGraphWireItem => ({
    id: String(i + 1), title: "Work " + (i + 1), status: alerts[i + 1] ?? "in_progress", revision: 1,
    created_at: new Date(i * 60000).toISOString(),
  }));
  const edges = items.slice(1).map((item, i): WorkGraphWireEdge => ({
    kind: "blocks", from_id: items[shape === "hub" ? 0 : i]!.id, to_id: item.id,
  }));
  if (groups) {
    for (const [i, item] of items.entries()) {
      item.owner = { key: { kind: "agent", id: "worker-" + i % 12 }, display_name: "Worker " + i % 12 };
      if (i % 20) edges.push({ kind: "parent", from_id: item.id, to_id: items[i - i % 20]!.id });
    }
  }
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
  it("ranks blockers on demand, traces one and returns to the same controls", () => {
    const { view, center } = graph("chain");
    const rows = () => view.container.querySelectorAll<HTMLButtonElement>(".work-impact__trace");
    expect(rows()).toHaveLength(0);
    fireEvent.click(view.getByRole("button", { name: "Impact" }));
    expect(rows()).toHaveLength(6);
    expect(rows()[0]!.textContent).toContain("999 downstream");
    fireEvent.change(view.getByLabelText("Rank blockers by"), { target: { value: "sole" } });
    fireEvent.click(view.getByLabelText("Next blockers"));
    expect(rows()[0]!.dataset.source).toBe("7");
    fireEvent.click(rows()[0]!);
    expect(center()).toBe("Work 7");
    fireEvent.click(view.getByTestId("workgraph-trace-back"));
    expect(rows()[0]!.dataset.source).toBe("7");
    expect(document.activeElement).toBe(rows()[0]);
    expect((view.getByLabelText("Rank blockers by") as HTMLSelectElement).value).toBe("sole");
  });

  it("offers a single source for 999 direct dependents without adding the whole fan", () => {
    const { view, center } = graph("hub");
    fireEvent.click(view.getByRole("button", { name: "Impact" }));
    expect(view.container.querySelectorAll(".work-impact__trace")).toHaveLength(1);
    const trace = view.getByRole("button", { name: /Trace from Work 1\./ });
    expect(trace.textContent).toContain("999 direct");
    fireEvent.click(trace);
    expect(center()).toBe("Work 1");
    expect(view.getByTestId("workgraph-trace-center").contains(document.activeElement)).toBe(true);
    fireEvent.click(view.getByTestId("workgraph-trace-back"));
    expect(view.getByTestId("workgraph-impact")).toBeTruthy();
  });


  it("pages between holders and goals and drills down to just their dependencies", () => {
    const { view } = graph("chain", true);
    const button = (name: string) => view.getByRole("button", { name });
    const rows = () => view.container.querySelectorAll<HTMLButtonElement>(".work-flow");
    fireEvent.click(button("Impact"));
    fireEvent.click(button("Holders"));
    expect(rows()).toHaveLength(6);
    fireEvent.click(view.getByLabelText("Next holder pairs"));
    const target = rows()[2]!;
    const pair = target.dataset.pair;
    fireEvent.click(target);
    expect(document.activeElement).toBe(button("Back to holders"));
    expect(view.getAllByTestId("workgraph-overview-link")).toHaveLength(6);
    fireEvent.click(view.getByLabelText("Next links"));
    fireEvent.keyDown(button("Back to holders"), { key: "Escape" });
    expect(rows()[2]!.dataset.pair).toBe(pair);
    expect(document.activeElement).toBe(rows()[2]);
    fireEvent.click(button("Goals"));
    expect(rows()).toHaveLength(6);
    expect(rows()[0]!.textContent).toContain("Work 1");
    fireEvent.click(rows()[0]!);
    const links = view.getAllByTestId("workgraph-overview-link");
    expect(links).toHaveLength(1);
    expect(links[0]!.textContent).toBe("Work 20blocksWork 21");
    fireEvent.click(button("Back to goals"));
    expect(document.activeElement).toBe(rows()[0]);
    fireEvent.click(button("Items"));
    expect(view.getByLabelText("Rank blockers by")).toBeTruthy();
  });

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

  it("jumps between adjacent blocked steps, wraps and returns to the previous selection", () => {
    const { view, center } = graph("chain", false, { 8: "blocked", 9: "blocked", 37: "failed", 998: "blocked" });
    const slider = view.getByRole("slider");
    const blocked = view.getByRole("button", { name: /Next blocked step, 3 blocked, step 8 of 1,000/ });
    fireEvent.click(blocked);
    expect(center()).toBe("Work 8");
    fireEvent.click(blocked);
    expect(center()).toBe("Work 9");
    fireEvent.click(blocked);
    expect(center()).toBe("Work 998");
    fireEvent.click(blocked);
    expect(center()).toBe("Work 8");
    const failed = view.getByRole("button", { name: /Next failed step, 1 failed, step 37/ });
    fireEvent.click(failed);
    expect(slider.getAttribute("aria-valuetext")).toBe("Step 37 of 1,000 · Work 37 · Failed");
    expect(failed.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(view.getByTestId("workgraph-trace-back"));
    expect(center()).toBe("Work 8");
    fireEvent.change(slider, { target: { value: "999" } });
    expect(blocked.getAttribute("aria-label")).toContain("step 8 of 1,000");
  });

  it("draws one bounded set of marks for even a fully blocked chain", () => {
    const { view, center } = graph("chain", false, Object.fromEntries(
      Array.from({ length: 1_000 }, (_, i) => [i + 1, "blocked" as const]),
    ));
    const marks = view.container.querySelectorAll(".work-links__rail path");
    expect(marks).toHaveLength(1);
    expect(marks[0]!.getAttribute("d")!.match(/M/g)!.length).toBeLessThanOrEqual(257);
    fireEvent.click(view.getByRole("button", { name: /Next blocked step, 1,000 blocked/ }));
    expect(center()).toBe("Work 3");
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
