import { compareDisplayNames } from "../../../console-core/src/display-order";
import type { VizEdge, VizLane, VizNode } from "../viz/graph/types";

export interface TopologyCluster {
  id: string;
  label: string;
  members: VizNode[];
  working: number;
  internal: VizEdge[];
  /** Other group's id to the original typed links in either direction. */
  neighbors: Map<string, VizEdge[]>;
}

function memberRank(node: VizNode) {
  return node.kind === "coordinator" ? 0 : node.kind === "helper" ? 2 : 1;
}

/** The groups use the same filtered nodes and links as Topology's List.
 * Keep a single link in both indexes, including its direction and traffic
 * count. Never reconstruct or split an edge id to recover the endpoints. */
export function topologyClusters(nodes: readonly VizNode[], edges: readonly VizEdge[], lanes: readonly VizLane[]) {
  const clusters = new Map<string, TopologyCluster>();
  const byId = new Map<string, VizNode>();
  const laneOrder = new Map(lanes.map((lane, i) => [lane.id, i]));
  for (const node of nodes) {
    if (byId.has(node.id)) continue;
    byId.set(node.id, node);
    const id = node.lane ?? "";
    let cluster = clusters.get(id);
    if (!cluster) {
      const label = lanes[laneOrder.get(id) ?? -1]?.label || id || "Other";
      cluster = { id, label, members: [], working: 0, internal: [], neighbors: new Map() };
      clusters.set(id, cluster);
    }
    cluster.members.push(node);
    if (node.live) cluster.working++;
  }
  for (const cluster of clusters.values()) {
    cluster.members.sort((a, b) => memberRank(a) - memberRank(b) || compareDisplayNames(a.label, b.label));
  }
  let pairs = 0;
  for (const edge of edges) {
    const source = byId.get(edge.from);
    const target = byId.get(edge.to);
    if (!source || !target) continue;
    const from = clusters.get(source.lane ?? "")!;
    const to = clusters.get(target.lane ?? "")!;
    if (from === to) {
      from.internal.push(edge);
      continue;
    }
    let links = from.neighbors.get(to.id);
    if (!links) {
      links = [];
      from.neighbors.set(to.id, links);
      to.neighbors.set(from.id, links);
      pairs++;
    }
    links.push(edge);
  }
  const groups = [...clusters.values()].sort((a, b) =>
    (laneOrder.get(a.id) ?? Infinity) - (laneOrder.get(b.id) ?? Infinity) || compareDisplayNames(a.label, b.label));
  return { groups, clusters, byId, pairs };
}

export type ClusterIndex = ReturnType<typeof topologyClusters>;

export function connectedClusters(index: ClusterIndex, group: TopologyCluster) {
  return Array.from(group.neighbors, ([id, links]) => ({ group: index.clusters.get(id)!, links }))
    .sort((a, b) => b.links.length - a.links.length || compareDisplayNames(a.group.label, b.group.label));
}
