import React from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { VizEdge, VizNode } from "../viz/graph/types";
import { topologyClusters, type ClusterIndex } from "./cluster-model";
import { ClusterBrowser } from "./cluster-browser";

const id = (key: string) => screen.getByTestId("topology-group-" + key);
const search = (value: string) => fireEvent.change(id("search"), { target: { value } });
const press = (key: string) => fireEvent.keyDown(document.activeElement!, { key });
const groups = Array.from({ length: 32 }, (_, i) => ({ id: String(i), label: "Group " + i }));
const nodes: VizNode[] = Array.from({ length: 520 }, (_, i) => ({
  id: "node:" + i,
  lane: String(i < 100 ? i % 32 : (i - 100) % 20),
  kind: i < 100 ? "agent" : "helper",
  label: (i < 100 ? "Member " : "Worker ") + i,
  live: i % 2 === 0,
}));
const edges: VizEdge[] = [
  { id: "wire", from: "node:6", to: "node:31", relation: "wired" },
  { id: "started", from: "node:6", to: "node:106", relation: "lineage", directed: true },
  { id: "incoming", from: "node:6", to: "node:31", relation: "traffic", weight: 3, directed: true },
  { id: "outgoing", from: "node:31", to: "node:38", relation: "traffic", weight: 12, directed: true },
];

function setup(index: ClusterIndex = topologyClusters(nodes, edges, groups)) {
  const pick = vi.fn();
  const view = (value: ClusterIndex) => (
    <ClusterBrowser index={value} onSelect={pick} selection={null}>
      {() => <div data-testid="map" />}
    </ClusterBrowser>
  );
  const { rerender } = render(view(index));
  return { pick, refresh: (value: ClusterIndex) => rerender(view(value)) };
}

describe("Topology group navigation", () => {
  it("can find one of 420 helpers without mounting the map and restores the member search", () => {
    const { pick } = setup();
    expect(screen.queryByTestId("map")).toBeNull();
    expect(screen.getByRole("heading", { level: 3, name: "32 groups" })).toBeVisible();
    expect(screen.getAllByTestId(/^topology-group:/)).toHaveLength(24);
    search("Worker 519");
    const groupId = "topology-group:19";
    fireEvent.click(screen.getByTestId(groupId));
    expect(screen.getByRole("heading", { level: 3, name: "Group 19" })).toBeVisible();
    expect(screen.getAllByTestId(/^topology-group-member:/)).toHaveLength(1);
    fireEvent.click(id("member:node:519"));
    expect(pick).toHaveBeenCalledWith({ kind: "agent", id: "node:519" });
    id("search").focus();
    press("Escape");
    expect(id("search")).toHaveValue("");
    expect(screen.getAllByTestId(/^topology-group-member:/)).toHaveLength(16);
    fireEvent.click(screen.getByRole("button", { name: "Next members" }));
    const results = id("results");
    results.scrollTop = 91;
    fireEvent.click(id("switch"));
    expect(screen.getByTestId("map")).toBeInTheDocument();
    fireEvent.click(id("switch"));
    expect(id("results").scrollTop).toBe(91);
    expect(id("member:node:519")).toBeInTheDocument();
    fireEvent.click(id("back"));
    expect(id("search")).toHaveValue("Worker 519");
    expect(document.activeElement).toBe(screen.getByTestId(groupId));
  });

  it("keeps endpoints in their group columns, with the original direction, totals and link actions", () => {
    const { pick } = setup();
    fireEvent.click(screen.getByRole("button", { name: "Next groups" }));
    fireEvent.click(screen.getByTestId("topology-group:31"));
    expect(id("neighbor:6")).toHaveTextContent("1 wired · 15 messages");
    expect(id("neighbor:6")).toHaveTextContent("3 links");
    fireEvent.click(id("neighbor:6"));
    const incoming = id("link:incoming");
    expect(incoming.firstElementChild).toHaveTextContent("Member 31");
    expect(incoming).toHaveAccessibleName("Member 6 to Member 31 · 3 messages");
    expect(incoming.querySelector("[data-directed=in]")).toBeTruthy();
    expect(id("link:outgoing").querySelector("[data-directed=out]")).toBeTruthy();
    expect(id("link:wire").querySelector("[data-directed]")).toBeFalsy();
    search("messages");
    expect(screen.getAllByTestId(/^topology-group-link:/)).toHaveLength(2);
    fireEvent.click(incoming);
    expect(pick).toHaveBeenCalledWith({ kind: "edge", id: "incoming" });
    press("Escape");
    expect(document.activeElement).toBe(id("neighbor:6"));
    press("Escape");
    expect(document.activeElement).toBe(screen.getByTestId("topology-group:31"));
    expect(screen.getAllByTestId(/^topology-group:/)).toHaveLength(8);
  });

  it("falls back to the surviving group when a link disappears on refresh", () => {
    const { refresh } = setup();
    fireEvent.click(screen.getByTestId("topology-group:6"));
    fireEvent.click(id("neighbor:6"));
    expect(id("link:started")).toBeInTheDocument();
    refresh(topologyClusters(nodes, edges.filter(edge => edge.id !== "started"), groups));
    expect(id("neighbor:31")).toBeInTheDocument();
    expect(screen.queryByTestId("topology-group-neighbor:6")).toBeNull();
    refresh(topologyClusters(nodes.filter(node => node.lane !== "6"), [], groups));
    expect(screen.queryByTestId("topology-group:6")).toBeNull();
    expect(screen.getByTestId("topology-group:5")).toBeInTheDocument();
  });

  it("pins one group on the full map and returns to its card on the right page", () => {
    const links = nodes.slice(1, 32).map((node, i): VizEdge => ({
      from: nodes[0]!.id, to: node.id, relation: "wired", id: "wire" + i,
    }));
    render(
      <ClusterBrowser index={topologyClusters(nodes, links, groups)} onSelect={vi.fn()} selection={null}>
        {focus => <button type="button" onClick={() => focus!.onChange("31")}>{focus?.showAll ? "All pairs" : "Focus 31"}</button>}
      </ClusterBrowser>,
    );
    fireEvent.click(id("switch"));
    fireEvent.click(screen.getByRole("button", { name: "Focus 31" }));
    expect(screen.getByTestId("topology-focus-group")).toHaveTextContent("Group 31");
    fireEvent.click(screen.getByRole("button", { name: "All links" }));
    expect(screen.getByRole("button", { name: "All pairs" })).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Inspect group" }));
    expect(id("neighbor:0")).toHaveTextContent("Group 0");
    fireEvent.click(id("back"));
    expect(document.activeElement).toBe(screen.getByTestId("topology-group:31"));
  });

  it("leaves a sparse, readable map open and offers access to its groups", () => {
    setup(topologyClusters(nodes.slice(0, 10), edges, groups));
    expect(screen.getByTestId("map")).toBeInTheDocument();
    fireEvent.click(id("switch"));
    fireEvent.click(screen.getByTestId("topology-group:1"));
    expect(id("member:node:1")).toBeInTheDocument();
    fireEvent.click(id("tab:connections"));
    expect(screen.getByRole("button", { name: "View members" })).toBeInTheDocument();
  });
});
