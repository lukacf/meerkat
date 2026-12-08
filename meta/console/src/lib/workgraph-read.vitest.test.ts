import { describe, expect, it } from "vitest";

import type { WorkGraphSnapshotResult, WorkGraphWireItem } from "../types";
import { readWorkGraphLedger } from "./workgraph-read";

// What the WorkGraph panel reads: one page of every status, and, only when
// that page was cut, the unfinished items in a read of their own, so a long
// history of finished items never pushes open work out of the panel.

const AT = "2026-11-18T09:00:00Z";
const item = (id: string, status = "open"): WorkGraphWireItem => ({ id, title: id, status, revision: 1, created_at: AT, updated_at: AT });

type Params = { include_terminal?: boolean; limit: number };

function reader(answers: Array<WorkGraphSnapshotResult | null | Error>) {
  const calls: Params[] = [];
  const read = async (params: Params) => {
    calls.push(params);
    const answer = answers[calls.length - 1];
    if (answer instanceof Error) throw answer;
    return answer ?? null;
  };
  return { read, calls };
}

describe("readWorkGraphLedger", () => {
  it("reads once when the page holds the whole ledger", async () => {
    const { read, calls } = reader([{
      captured_at: AT,
      event_high_water_mark: 12,
      items: [item("a"), item("b", "completed")],
      edges: [{ kind: "blocks", from_id: "b", to_id: "a" }],
      attention: [],
      ready_item_ids: ["a"],
      total_items: 2,
      truncated: false,
    }]);
    const ledger = await readWorkGraphLedger(read, 1000);
    expect(calls).toEqual([{ include_terminal: true, limit: 1000 }]);
    expect(ledger.items.map((entry) => entry.id)).toEqual(["a", "b"]);
    expect(ledger.edges.length).toBe(1);
    expect(ledger.readyItemIds).toEqual(["a"]);
    expect(ledger.capturedAt).toBe(AT);
    expect(ledger.eventHighWaterMark).toBe(12);
    expect(ledger.truncated).toBe(false);
    expect(ledger.total).toBe(2);
    expect(ledger.liveComplete).toBe(true);
  });

  it("reads the unfinished items on their own when the page was cut, and joins the two", async () => {
    const { read, calls } = reader([
      {
        captured_at: AT,
        event_high_water_mark: 40,
        // The most recently updated: two finished items and one open one.
        items: [item("done-1", "completed"), item("done-2", "cancelled"), item("fresh")],
        edges: [{ kind: "blocks", from_id: "done-1", to_id: "fresh" }],
        attention: [{ binding_id: "bind-1", work_ref: { item_id: "fresh" } }],
        ready_item_ids: ["fresh"],
        total_items: 9,
        truncated: true,
      },
      {
        captured_at: "2026-11-18T09:00:01Z",
        event_high_water_mark: 41,
        // The working set: the open item above and one nobody touched for weeks.
        items: [{ ...item("fresh"), revision: 2 }, item("stale", "blocked")],
        edges: [{ kind: "blocks", from_id: "fresh", to_id: "stale" }],
        attention: [{ binding_id: "bind-1", work_ref: { item_id: "fresh" } }, { binding_id: "bind-2", work_ref: { item_id: "stale" } }],
        ready_item_ids: [],
        total_items: 2,
        truncated: false,
      },
    ]);
    const ledger = await readWorkGraphLedger(read, 3);
    // The second read asks for the working set: no terminal rows.
    expect(calls).toEqual([{ include_terminal: true, limit: 3 }, { limit: 3 }]);
    expect(ledger.items.map((entry) => entry.id).sort()).toEqual(["done-1", "done-2", "fresh", "stale"]);
    // An item both reads hold is the later read's.
    expect(ledger.items.find((entry) => entry.id === "fresh")?.revision).toBe(2);
    expect(ledger.edges.map((edge) => `${edge.from_id}>${edge.to_id}`).sort()).toEqual(["done-1>fresh", "fresh>stale"]);
    expect(ledger.attention.map((binding) => binding.binding_id).sort()).toEqual(["bind-1", "bind-2"]);
    // Readiness of an item the later read holds is the later read's.
    expect(ledger.readyItemIds).toEqual([]);
    expect(ledger.capturedAt).toBe("2026-11-18T09:00:01Z");
    expect(ledger.eventHighWaterMark).toBe(41);
    expect(ledger.truncated).toBe(true);
    expect(ledger.total).toBe(9);
    expect(ledger.liveTotal).toBe(2);
    expect(ledger.liveComplete).toBe(true);
  });

  it("says so when even the unfinished items do not fit one read", async () => {
    const { read } = reader([
      { captured_at: AT, items: [item("a"), item("b")], edges: [], ready_item_ids: [], total_items: 50, truncated: true },
      { captured_at: AT, items: [item("a"), item("c")], edges: [], ready_item_ids: ["c"], total_items: 30, truncated: true },
    ]);
    const ledger = await readWorkGraphLedger(read, 2);
    expect(ledger.items.map((entry) => entry.id).sort()).toEqual(["a", "b", "c"]);
    expect(ledger.readyItemIds).toEqual(["c"]);
    expect(ledger.liveTotal).toBe(30);
    expect(ledger.liveComplete).toBe(false);
  });

  it("takes a full page from a runtime that reports no cut as one that may have more", async () => {
    const { read, calls } = reader([
      { captured_at: AT, items: [item("a"), item("b", "completed")], edges: [], ready_item_ids: ["a"] },
      { captured_at: AT, items: [item("a")], edges: [], ready_item_ids: ["a"] },
    ]);
    const ledger = await readWorkGraphLedger(read, 2);
    expect(calls.length).toBe(2);
    expect(ledger.truncated).toBe(true);
    expect(ledger.total).toBe(null);
    // One item on a page of two: the working set was not cut.
    expect(ledger.liveComplete).toBe(true);
  });

  it("answers an empty ledger for a runtime that answers nothing", async () => {
    const { read, calls } = reader([null]);
    const ledger = await readWorkGraphLedger(read, 1000);
    expect(calls.length).toBe(1);
    expect(ledger.items).toEqual([]);
    expect(ledger.capturedAt).toBe(null);
    expect(ledger.readyItemIds).toBe(null);
    expect(ledger.liveComplete).toBe(true);
  });

  it("lets a refused read through to its caller, which shows no access", async () => {
    const refused = Object.assign(new Error("access denied"), { code: -32030 });
    const { read } = reader([refused]);
    await expect(readWorkGraphLedger(read, 1000)).rejects.toBe(refused);
  });
});
