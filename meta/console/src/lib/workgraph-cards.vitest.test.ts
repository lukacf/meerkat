import { describe, expect, it } from "vitest";
import { applyWorkGraphFilter, WORKGRAPH_DEFAULT_FILTER, workGraphFilterCleared } from "./workgraph-filter";
import { preferWorkCards } from "./workgraph-overview";
import { buildWorkGraphModel } from "./workgraph-layout";
import { groupWorkCards, orderWorkCards, workCardRows, type CardOrder } from "./workgraph-cards";

const owner = (id: string) => ({ key: { id, kind: "agent" }, display_name: "Coordinator" });
const model = buildWorkGraphModel({
  items: [
    { id: "a", title: "Rollout 11", owner: owner("1"), status: "in_progress", created_at: "2026-01-03" },
    { id: "b", title: "Rollout 4", owner: owner("2"), status: "in_progress", priority: "low", created_at: "2026-01-04" },
    { id: "c", title: "Rollout 3", status: "open", priority: "high", created_at: "2026-01-02", updated_at: "2026-01-06" },
    { id: "d", title: "Rollout 5", status: "blocked", labels: ["release"], created_at: "2026-01-05" },
    { id: "e", title: "Rollout 6", status: "failed" },
    { id: "f", title: "Rollout 7", status: "completed", created_at: "malformed" },
  ],
  edges: [
    { kind: "parent", from_id: "b", to_id: "a" },
    { kind: "blocks", from_id: "a", to_id: "d" },
    { kind: "blocks", from_id: "a", to_id: "d" },
    { kind: "blocks", from_id: "c", to_id: "e" },
    { kind: "blocks", from_id: "f", to_id: "d" },
  ],
  readyItemIds: ["b", "c"],
});
const rows = workCardRows(model, new Set(model.order));
const ordered = (order: CardOrder) => orderWorkCards(rows, order).map(row => row.key);

describe("WorkGraph card index", () => {
  it("brings exceptions to the top and keeps reclaimable claims distinct from new work", () => {
    expect(ordered("attention")).toEqual(["d", "e", "b", "c", "a", "f"]);
    expect(ordered("priority")[0]).toBe("c");
    expect(ordered("priority").at(-1)).toBe("b");
    expect(ordered("blocking")[0]).toBe("a");
    expect(rows.filter(row => row.blocking).map(row => [row.key, row.blocking])).toEqual([["a", 1]]);
    expect(ordered("title")).toEqual(["c", "b", "d", "e", "f", "a"]);
  });

  it("orders by time with a creation fallback and unknown dates last in both directions", () => {
    expect(ordered("oldest")).toEqual(["c", "a", "b", "d", "e", "f"]);
    expect(ordered("newest")).toEqual(["d", "b", "a", "c", "e", "f"]);
    expect(ordered("updated")).toEqual(["c", "d", "b", "a", "e", "f"]);
    expect(rows.map(row => row.key)).toEqual(model.order);
  });

  it("accounts for every match once for every grouping, including unassigned work and goals", () => {
    for (const by of ["holder", "goal", "status", "priority"] as const) {
      const groups = groupWorkCards(model, rows, by);
      expect(groups.flatMap(group => group.rows.map(row => row.key)).sort()).toEqual([...model.order].sort());
      for (const group of groups) {
        expect([...group.counts.values()].reduce((a, b) => a + b)).toBe(group.rows.length);
      }
    }
    const holders = groupWorkCards(model, rows, "holder");
    expect(holders[0].name).toBe("Unassigned");
    expect(holders.slice(1).map(row => row.detail)).toEqual(["agent:1", "agent:2"]);
    const byGoal = groupWorkCards(model, rows, "goal");
    expect(byGoal.map(row => [row.name, row.rows.length])).toEqual([["No goal", 4], ["Rollout 11", 2]]);
    expect(groupWorkCards(model, rows, "status").map(row => row.name)).toEqual([
      "Blocked", "Failed", "Ready to reclaim", "Ready", "In progress", "Completed",
    ]);
    expect(groupWorkCards(model, rows, "none")).toEqual([]);
  });

  it("does not mistake context for results and counts priorities under the other filters", () => {
    const filter = { ...WORKGRAPH_DEFAULT_FILTER, priorities: ["low"] };
    const filtered = applyWorkGraphFilter(model, filter, { keep: ["e"] });
    expect([...filtered.context].sort()).toEqual(["a", "e"]);
    const matches = workCardRows(model, filtered.shown, filtered.context);
    expect(matches.map(row => row.key)).toEqual(["b"]);
    expect(groupWorkCards(model, matches, "goal")[0].name).toBe("Rollout 11");
    expect(filtered.priorities.map(({ label, count }) => [label, count])).toEqual([["High", 1], ["Medium", 2], ["Low", 1]]);
    expect(filtered.holders.map(row => row.id)).toEqual(["agent:2"]);
    expect(filtered.labels).toEqual([]);
    const underLabel = applyWorkGraphFilter(model, { ...filter, labels: ["release"] });
    expect(underLabel.matched.size).toBe(0);
    expect(underLabel.priorities.map(row => row.id)).toEqual(["medium"]);
    expect(workGraphFilterCleared(filter)).toEqual(WORKGRAPH_DEFAULT_FILTER);
  });

  it("allows groups to be ranked separately from their work, keeping status order fixed", () => {
    const order = (by: "holder" | "status", rank: "name" | "attention" | "size") =>
      groupWorkCards(model, rows, by, rank).map(group => group.key);
    expect(order("holder", "size")).toEqual(["holder:", "holder:agent:1", "holder:agent:2"]);
    expect(order("holder", "name")).toEqual(["holder:agent:1", "holder:agent:2", "holder:"]);
    expect(order("holder", "attention")).toEqual(["holder:", "holder:agent:2", "holder:agent:1"]);
    expect(order("status", "name")).toEqual(order("status", "attention"));
  });

  it("prefers Cards for independent work even beside a dense cluster of links", () => {
    const items = Array.from({ length: 60 }, (_, i) => ({ id: String(i), status: "open" }));
    const group = items.slice(0, 12);
    const edges = group.flatMap((source, i) => group.slice(i + 1).map(target =>
      ({ kind: "blocks", from_id: source.id, to_id: target.id })));
    const mixed = buildWorkGraphModel({ items, edges });
    expect(preferWorkCards(mixed, new Set(mixed.order))).toBe(true);
    expect(preferWorkCards(mixed, new Set(mixed.order.slice(-32)))).toBe(false);
    const connected = buildWorkGraphModel({ items, edges: [
      ...edges, ...items.slice(12, 30).map(task => ({ kind: "parent", from_id: task.id, to_id: "1" })),
    ] });
    expect(preferWorkCards(connected, new Set(connected.order))).toBe(false);
    expect(preferWorkCards(connected, new Set(items.slice(12).map(row => row.id)))).toBe(true);
  });

  it("has no canvas cap and never needs to index items outside the supplied read", () => {
    const large = buildWorkGraphModel({
      items: Array.from({ length: 5200 }, (_, i) => ({ id: String(i), status: "in_progress", owner: owner(String(i % 520)) })),
      edges: [],
    });
    const all = workCardRows(large, new Set([...large.order, "unknown"]));
    expect(all.length).toBe(5200);
    const groups = groupWorkCards(large, all, "holder");
    expect(groups.length).toBe(520);
    expect(groups.every(group => group.rows.length === 10)).toBe(true);
  });
});
