import { describe, expect, it } from "vitest";
import type { WorkGraphWireEdge, WorkGraphWireItem } from "../types";
import { buildWorkGraphModel, workGraphDependencies } from "./workgraph-layout";
import { buildWorkGraphOverview, groupBreakdown, orderedGroupItems } from "./workgraph-overview";

function ledger(count: number, holders = 12) {
  const items: WorkGraphWireItem[] = Array.from({ length: count }, (_, i) => ({
    id: String(i), title: "Work " + i, status: i < count - 9 ? "in_progress" : i === count - 9 ? "blocked" : "open",
    owner: holders ? { key: { kind: "agent", id: "agent-" + i % holders }, display_name: "Worker " + i % holders } : undefined,
    revision: 1, created_at: new Date(i * 60000).toISOString(),
  }));
  const edges: WorkGraphWireEdge[] = [
    { kind: "parent", from_id: "1", to_id: "0" },
    { kind: "parent", from_id: "3", to_id: "2" },
    { kind: "related", from_id: "1", to_id: "2" },
    { kind: "related", from_id: "3", to_id: "4" },
    { kind: "derived_from", from_id: "0", to_id: "10" },
  ];
  return { items, edges, readyItemIds: ["7", "8", ...items.slice(-8, -1).map(item => item.id!)] };
}

describe("WorkGraph overview", () => {
  it("keeps all three links at full detail and groups independent work once", () => {
    const model = buildWorkGraphModel(ledger(200));
    const map = buildWorkGraphOverview(model, new Set(model.order), undefined, []);
    expect(map.links.map(link => [link.kind, link.from, link.to])).toEqual([
      ["related", "1", "2"], ["related", "3", "4"], ["derived_from", "0", "10"],
    ]);
    expect(map.goalCount).toBe(4);
    expect(map.goals.map(group => group.name)).toEqual(["Work 0", "Work 2"]);
    expect(map.otherCount).toBe(196);
    expect(map.groupBy).toBe("holder");
    expect(map.holder).toHaveLength(12);
    for (const by of ["status", "holder"] as const) {
      const shown = [...map.goals, ...map[by]].flatMap(row => row.items.map(item => item.id));
      expect(shown).toHaveLength(200);
      expect(new Set(shown)).toEqual(new Set(model.order));
    }
    expect(map.status.map(group => [group.name, group.items.length])).toEqual([
      ["Blocked", 1], ["Ready to reclaim", 2], ["Ready", 7], ["In progress", 185], ["Open", 1],
    ]);
    expect(groupBreakdown(map.holder[0]!)[0]).toMatchObject({ state: "blocked", count: 1 });
    expect(orderedGroupItems(map.holder[0]!)[0]?.id).toBe("191");
  });

  it("retains the parent name without counting context and respects hidden links", () => {
    const model = buildWorkGraphModel(ledger(200));
    const visible = new Set(["0", "1", "2", "3", "4"]);
    const context = new Set(["0", "2"]);
    const map = buildWorkGraphOverview(model, visible, context, ["related"]);
    expect(map.links).toHaveLength(0);
    expect(map.goals.map(group => [group.name, group.items.map(item => item.id)])).toEqual([
      ["Work 0", ["1"]], ["Work 2", ["3"]],
    ]);
    expect(map.goalCount + map.otherCount).toBe(3);
  });

  it("starts with statuses at both extremes and covers every loaded item beyond the card cap", () => {
    for (const count of [0, 520]) {
      const model = buildWorkGraphModel({ ...ledger(1000, count), edges: [] });
      const map = buildWorkGraphOverview(model, new Set(model.order), undefined, []);
      expect(map.groupBy).toBe("status");
      expect(map.holder).toHaveLength(count || 1);
      expect(map.otherCount).toBe(1000);
      expect(map.status.flatMap(row => row.items)).toHaveLength(1000);
    }
  });

  it("traces both directions across a cycle without following a related item's own chain", () => {
    const data = ledger(200);
    data.edges.push(
      { kind: "blocks", from_id: "5", to_id: "6" },
      { kind: "blocks", from_id: "6", to_id: "7" },
      { kind: "blocks", from_id: "7", to_id: "5" },
      { kind: "related", from_id: "6", to_id: "8" },
      { kind: "blocks", from_id: "8", to_id: "9" },
      { kind: "blocks", from_id: "8", to_id: "5" },
      { kind: "related", from_id: "6", to_id: "10" },
      { kind: "blocks", from_id: "10", to_id: "11" },
      { kind: "related", from_id: "10", to_id: "7" },
    );
    const scope = workGraphDependencies(buildWorkGraphModel(data), "6")!;
    expect([...scope.items].sort()).toEqual(["10", "5", "6", "7", "8"]);
    expect(scope.links.map(link => link.id).sort()).toEqual([
      "blocks:5:6", "blocks:6:7", "blocks:7:5", "blocks:8:5", "related:6:10", "related:6:8",
    ]);
  });

  it("shows critical steps in path order across goals before other relations", () => {
    const data = ledger(200);
    data.edges.push(
      { kind: "blocks", from_id: "10", to_id: "1" },
      { kind: "blocks", from_id: "3", to_id: "10" },
    );
    const model = buildWorkGraphModel(data);
    const map = buildWorkGraphOverview(model, new Set(model.order), undefined, []);
    expect(map.links.slice(0, 2).map(link => link.id)).toEqual(model.criticalPath.edgeIds);
    expect(map.links.map(link => link.from).slice(0, 2)).toEqual(["3", "10"]);
    expect(map.links).toHaveLength(5);
    expect(buildWorkGraphOverview(model, new Set(model.order), undefined, ["blocks"]).links).toHaveLength(3);
  });
});
