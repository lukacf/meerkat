import { describe, expect, it } from "vitest";
import { buildWorkGraphModel, type WorkGraphModelInput } from "./workgraph-layout";
import { createWorkGraphProjection } from "./workgraph-projection";

const at = (ms: number) => new Date(ms).toISOString();
const snapshot = (): WorkGraphModelInput => ({
  items: [
    { id: "a", revision: 2, title: "Design", owner: { key: { id: "alpha" } }, evidence_refs: [{ id: "private" }] },
    { id: "b", revision: 3, title: "Review", labels: ["UI", "UX"] },
  ],
  edges: [{ kind: "blocks", from_id: "a", to_id: "b" }],
  attention: [{ binding_id: "1", work_ref: { item_id: "a" }, status: { state: "active" } }],
  readyItemIds: ["a"],
  capturedAt: at(10),
});

describe("WorkGraph projection across refreshes", () => {
  it("counts the last valid copy per ID and keeps the same critical path when drawing later", () => {
    const input = snapshot();
    const result = createWorkGraphProjection()({
      ...input, items: [{ id: "a", status: "failed" }, {}, ...input.items, { id: "c", status: "cancelled" }],
    });
    expect(result.summary).toMatchObject({ total: 3, open: 2, cancelled: 1, failed: 0 });
    expect(result.criticalPath.itemIds).toEqual(["a", "b"]);
    const model = result.model;
    expect(result.model).toBe(model);
    expect(model.criticalPath).toBe(result.criticalPath);
    expect(model.counts).toMatchObject(result.summary);
    expect(model.invalidCount).toBe(2);
  });

  it("retains the layout, links and outline inputs across equal wire copies", () => {
    const project = createWorkGraphProjection();
    const first = project(snapshot());
    expect(project({ ...snapshot(), capturedAt: at(20) })).toBe(first);
    expect(createWorkGraphProjection()(snapshot())).not.toBe(first);
  });

  it("replaces the projection when any visible data changes, even at the same revision", () => {
    const { items, edges, attention } = snapshot();
    const changes: Partial<WorkGraphModelInput>[] = [
      { items: [{ ...items[0], evidence_refs: [] }, items[1]!] },
      { items: [{ ...items[0], owner: { key: { id: "beta" } } }, items[1]!] },
      { items: [items[0]!, { ...items[1], labels: ["UX", "UI"] }] },
      { items: [...items].reverse() },
      { edges: [{ ...edges[0], kind: "parent" }] },
      { attention: [{ ...attention![0], status: { state: "paused" } }] },
      { readyItemIds: ["b"] },
      { readyItemIds: null },
      { finishedHeld: false },
      { liveComplete: false },
      { items: [], edges: [], attention: [], readyItemIds: [] },
    ];
    for (const change of changes) {
      const project = createWorkGraphProjection();
      const first = project(snapshot());
      const next = { ...snapshot(), ...change };
      const result = project(next);
      expect(result).not.toBe(first);
      expect(result.model).toEqual(buildWorkGraphModel(next));
      expect(project(snapshot())).not.toBe(first);
    }
  });

  it.each(["not_before", "due_at", "snoozed_until"])("respects %s at the server read time in either direction", field => {
    const project = createWorkGraphProjection();
    const read = (ms: number) => project({
      items: [{ id: "a", [field]: at(20) }], edges: [], readyItemIds: [], capturedAt: at(ms), now: 500,
    });
    const first = read(10);
    expect(first.model.items.get("a")?.waitsUnseen).toBe(false);
    expect(read(19)).toBe(first);
    expect(read(20).model.items.get("a")?.waitsUnseen).toBe(true);
    expect(read(19).model.items.get("a")?.waitsUnseen).toBe(false);
  });

  it("rejudges an unchanged item when it enters or leaves the snapshot", () => {
    const project = createWorkGraphProjection();
    const input = { items: [{ id: "a", status: "open" }], edges: [], readyItemIds: [], capturedAt: at(10) };
    const retained = { ...input, outsideSnapshotIds: ["a"] };
    const first = project(retained);
    expect(first.model.items.get("a")?.waitsUnseen).toBe(false);
    expect(project({ ...input, outsideSnapshotIds: ["a"] })).toBe(first);
    expect(project(input).model.items.get("a")?.waitsUnseen).toBe(true);
    expect(project(retained).model.items.get("a")?.waitsUnseen).toBe(false);
  });

  it("uses local time for legacy readiness and checks the lease boundary", () => {
    const project = createWorkGraphProjection();
    const read = (now: number) => project({
      items: [{ id: "a", status: "in_progress", claim: { owner: { key: { id: "x" } }, lease_expires_at: at(20) } }],
      edges: [], capturedAt: at(5), now,
    });
    const first = read(10);
    expect(first.model.items.get("a")?.ready).toBe(false);
    expect(read(19)).toBe(first);
    expect(read(20).model.items.get("a")?.ready).toBe(true);
  });
});
