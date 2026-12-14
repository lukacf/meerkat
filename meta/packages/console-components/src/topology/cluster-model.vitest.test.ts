import { describe, expect, it } from "vitest";
import type { VizEdge, VizNode } from "../viz/graph/types";
import { connectedClusters, topologyClusters } from "./cluster-model";

const nodes: VizNode[] = [
  { id: "a", lane: "a:b", label: "Worker 10", kind: "agent" },
  { id: "z", lane: "a:b", label: "Worker 1", kind: "helper", live: true },
  { id: "a:2", lane: "a:b", label: "Worker 2", kind: "agent" },
  { id: "b", lane: "a:b", label: "Coordinator", kind: "coordinator", live: true },
  { id: "c", lane: "c", label: "Store", kind: "store" },
  { id: "d", lane: "a", label: "Reviews", kind: "agent" },
  { id: "f", lane: "b:c", label: "Inbox", kind: "source" },
];
const edges: VizEdge[] = [
  { id: "1", from: "b", to: "z", relation: "lineage" },
  { id: "2", from: "f", to: "d", relation: "route", directed: true },
  { id: "3", from: "b", to: "c", relation: "wired" },
  { id: "4", from: "z", to: "d", relation: "traffic", weight: 18, directed: true },
  { id: "5", from: "d", to: "a", relation: "traffic", weight: 5, directed: true },
];
const lanes = ["a:b", "b:c", "c", "a", "missing"].map(id => ({ id, label: "Team " + id }));

describe("Topology groups", () => {
  it("keeps the visible lane order, distinguishes pairs and indexes both directions without reversing links", () => {
    const index = topologyClusters(nodes, edges, lanes);
    expect(index.pairs).toBe(3);
    expect(index.groups.map(group => group.id)).toEqual(["a:b", "b:c", "c", "a"]);
    const group = index.groups[0]!;
    expect(group.members.map(node => node.id)).toEqual(["b", "a:2", "a", "z"]);
    expect(group.working).toBe(2);
    expect(group.internal).toEqual([edges[0]]);
    expect(group.neighbors.get("a")).toBe(index.clusters.get("a")!.neighbors.get("a:b"));
    expect(connectedClusters(index, group).map(peer => peer.links)).toEqual([[edges[3], edges[4]], [edges[2]]]);
  });

  it("ignores links to filtered members and omits their groups", () => {
    const index = topologyClusters(nodes.filter(n => n.kind !== "helper" && n.kind !== "source"), edges, lanes);
    expect(index.groups[0]!.internal).toHaveLength(0);
    expect(index.groups[0]!.working).toBe(1);
    expect(index.groups[0]!.neighbors.get("a")).toEqual([edges[4]]);
    expect(index.clusters.has("b:c")).toBe(false);
    expect(index.pairs).toBe(2);
  });
});
