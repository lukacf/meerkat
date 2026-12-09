import { describe, expect, it } from "vitest";

import type { WorkGraphEventsResult, WorkGraphSnapshotResult, WorkGraphWireEvent, WorkGraphWireItem } from "../types";
import {
  readWorkGraphActivity,
  readWorkGraphLedger,
  readWorkGraphPanel,
  workGraphLedgerNotice,
} from "./workgraph-read";

// What the WorkGraph panel reads. By default the working set alone (open, in
// progress and blocked items), with the finished ones counted by the runtime
// and not sent. Once a person asks for finished items: one page of every
// status, and, only when that page was cut, the working set in a read of its
// own, so a long history never pushes open work out of the panel. The
// ledger's events are read when a person asks for the activity, never with
// the items.

const AT = "2026-11-18T09:00:00Z";
const item = (id: string, status = "open"): WorkGraphWireItem => ({ id, title: id, status, revision: 1, created_at: AT, updated_at: AT });

type Params = { include_terminal?: boolean; limit: number; statuses?: string[] };

const FINISHED = new Set(["completed", "cancelled", "failed"]);

/// A ledger behind a door that answers as the runtime's snapshot does: the
/// working set unless finished rows are asked for, a status filter, cut at
/// the limit, with the count before the cut.
function door(ledger: WorkGraphWireItem[], options: { totals?: boolean } = {}) {
  const calls: Params[] = [];
  const read = async (params: Params): Promise<WorkGraphSnapshotResult> => {
    calls.push(params);
    const matching = ledger.filter((entry) => (
      (params.include_terminal === true || !FINISHED.has(entry.status || "open"))
      && (!params.statuses || params.statuses.includes(entry.status || "open"))
    ));
    const page = matching.slice(0, params.limit);
    return {
      captured_at: AT,
      event_high_water_mark: 7,
      items: page,
      edges: [],
      attention: [],
      ready_item_ids: [],
      ...(options.totals === false ? {} : { total_items: matching.length, truncated: page.length < matching.length }),
    };
  };
  return { read, calls };
}

/// The three reads that count finished items: each asks for one status and
/// for no item.
const COUNT_READS: Params[] = [
  { include_terminal: true, statuses: ["completed"], limit: 0 },
  { include_terminal: true, statuses: ["cancelled"], limit: 0 },
  { include_terminal: true, statuses: ["failed"], limit: 0 },
];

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

  it("says that it holds finished rows", async () => {
    const { read } = reader([{ captured_at: AT, items: [item("a", "completed")], edges: [], total_items: 1, truncated: false }]);
    expect((await readWorkGraphLedger(read, 1000)).finishedHeld).toBe(true);
  });
});

describe("readWorkGraphPanel", () => {
  /// 1,000 finished items (some cancelled, some failed) and 20 unfinished.
  const history = () => [
    ...Array.from({ length: 1000 }, (_, index) => item(
      `done-${index}`,
      index % 10 === 0 ? "cancelled" : index % 97 === 0 ? "failed" : "completed",
    )),
    ...Array.from({ length: 20 }, (_, index) => item(`open-${index}`, index % 2 ? "in_progress" : "open")),
  ];
  const countOf = (ledger: WorkGraphWireItem[], status: string) => ledger.filter((entry) => entry.status === status).length;

  it("reads the working set alone: of 1,000 finished and 20 open items it holds the 20", async () => {
    const ledger = history();
    const { read, calls } = door(ledger);
    const result = await readWorkGraphPanel(read, { limit: 1000, finished: false, counts: "changed", previous: null });
    expect(result.ledger.items.length).toBe(20);
    expect(result.ledger.items.every((entry) => !FINISHED.has(entry.status || "open"))).toBe(true);
    expect(result.ledger.finishedHeld).toBe(false);
    expect(result.ledger.liveComplete).toBe(true);
    expect(result.ledger.liveTotal).toBe(20);
    expect(result.ledger.eventHighWaterMark).toBe(7);
    // The read of the items asks for no finished row.
    expect(calls[0]).toEqual({ limit: 1000 });
    // The finished items are counted by the runtime, in reads that return no item.
    expect(calls.slice(1)).toEqual(COUNT_READS);
    expect(result.finishedCounts).toEqual({
      completed: countOf(ledger, "completed"),
      cancelled: countOf(ledger, "cancelled"),
      failed: countOf(ledger, "failed"),
    });
    expect(result.finishedCounts!.completed + result.finishedCounts!.cancelled + result.finishedCounts!.failed).toBe(1000);
  });

  it("counts the finished items again only when an item joined or left the working set", async () => {
    const ledger = history();
    const { read, calls } = door(ledger);
    const options = { limit: 1000, finished: false, counts: "changed" } as const;
    const first = await readWorkGraphPanel(read, { ...options, previous: null });
    expect(calls.length).toBe(4);

    // An item changed and none joined or left: one read, and the counts stand.
    ledger[1000] = { ...ledger[1000], status: "blocked", revision: 2 };
    const second = await readWorkGraphPanel(read, { ...options, previous: first.memory });
    expect(calls.length).toBe(5);
    expect(calls[4]).toEqual({ limit: 1000 });
    expect(second.ledger.items.find((entry) => entry.id === "open-0")?.status).toBe("blocked");
    expect(second.finishedCounts).toEqual(first.finishedCounts);

    // An item finished: it left the working set, so the counts are read again.
    ledger[1001] = { ...ledger[1001], status: "completed", revision: 2 };
    const third = await readWorkGraphPanel(read, { ...options, previous: second.memory });
    expect(calls.length).toBe(9);
    expect(third.ledger.items.length).toBe(19);
    expect(third.finishedCounts!.completed).toBe(first.finishedCounts!.completed + 1);

    // An item was created: it joined the working set.
    ledger.push(item("new"));
    const fourth = await readWorkGraphPanel(read, { ...options, previous: third.memory });
    expect(calls.length).toBe(13);
    expect(fourth.ledger.items.length).toBe(20);

    // Nothing changed: one read.
    await readWorkGraphPanel(read, { ...options, previous: fourth.memory });
    expect(calls.length).toBe(14);
  });

  it("counts the finished items for a person's own refresh whatever changed", async () => {
    const { read, calls } = door(history());
    const first = await readWorkGraphPanel(read, { limit: 1000, finished: false, counts: "changed", previous: null });
    await readWorkGraphPanel(read, { limit: 1000, finished: false, counts: "always", previous: first.memory });
    expect(calls.length).toBe(8);
    expect(calls.slice(5)).toEqual(COUNT_READS);
  });

  it("holds no count from a runtime that does not say how many items match", async () => {
    const { read, calls } = door(history(), { totals: false });
    const result = await readWorkGraphPanel(read, { limit: 1000, finished: false, counts: "changed", previous: null });
    expect(result.ledger.items.length).toBe(20);
    expect(result.finishedCounts).toBe(null);
    // It asked once and learned that the runtime does not count.
    expect(calls.length).toBe(2);
  });

  it("says so when more items are open than one read returns", async () => {
    const { read } = door(Array.from({ length: 30 }, (_, index) => item(`open-${index}`)));
    const result = await readWorkGraphPanel(read, { limit: 10, finished: false, counts: "changed", previous: null });
    expect(result.ledger.items.length).toBe(10);
    expect(result.ledger.truncated).toBe(true);
    expect(result.ledger.liveComplete).toBe(false);
    expect(result.ledger.liveTotal).toBe(30);
  });

  it("reads one page of every status once a person asks for finished items", async () => {
    const ledger = [item("a"), item("b", "completed"), item("c", "failed")];
    const { read, calls } = door(ledger);
    const first = await readWorkGraphPanel(read, { limit: 1000, finished: false, counts: "changed", previous: null });
    const shown = await readWorkGraphPanel(read, { limit: 1000, finished: true, counts: "changed", previous: first.memory });
    // One read: the rows themselves say how many finished.
    expect(calls.slice(4)).toEqual([{ include_terminal: true, limit: 1000 }]);
    expect(shown.ledger.items.map((entry) => entry.id)).toEqual(["a", "b", "c"]);
    expect(shown.ledger.finishedHeld).toBe(true);
    expect(shown.finishedCounts).toBe(null);
    // Back to the default: the counts are read again.
    const hidden = await readWorkGraphPanel(read, { limit: 1000, finished: false, counts: "changed", previous: shown.memory });
    expect(calls.length).toBe(9);
    expect(hidden.ledger.items.map((entry) => entry.id)).toEqual(["a"]);
    expect(hidden.finishedCounts).toEqual({ completed: 1, cancelled: 0, failed: 1 });
  });

  it("lets a refused read through to its caller", async () => {
    const refused = Object.assign(new Error("access denied"), { code: -32030 });
    await expect(readWorkGraphPanel(async () => { throw refused; }, { limit: 1000, finished: false, counts: "changed", previous: null }))
      .rejects.toBe(refused);
  });
});

describe("readWorkGraphPanel, the item a person has open", () => {
  const ledgerOf = () => [item("a"), item("b", "in_progress"), item("done", "completed"), item("dropped", "cancelled")];
  /// A read by id over the same ledger, with the ids it was asked for.
  function byId(ledger: WorkGraphWireItem[], options: { fail?: boolean } = {}) {
    const asked: string[] = [];
    const readItem = async (id: string) => {
      asked.push(id);
      if (options.fail) throw new Error("the read failed");
      return ledger.find((entry) => entry.id === id) ?? null;
    };
    return { readItem, asked };
  }
  const base = { limit: 1000, finished: false, counts: "changed" } as const;

  it("reads a finished item by its id when the working set lacks it, and no finished row", async () => {
    const ledger = ledgerOf();
    const { read, calls } = door(ledger);
    const { readItem, asked } = byId(ledger);
    const result = await readWorkGraphPanel(read, { ...base, previous: null, keep: ["done"], readItem });
    expect(asked).toEqual(["done"]);
    expect(result.kept).toEqual(["done"]);
    expect(result.ledger.items.map((entry) => entry.id)).toEqual(["a", "b", "done"]);
    // The working set alone was read: the finished rows were not.
    expect(result.ledger.finishedHeld).toBe(false);
    expect(calls.filter((call) => call.limit > 0)).toEqual([{ limit: 1000 }]);
    // The counts are the runtime's, the kept item among them.
    expect(result.finishedCounts).toEqual({ completed: 1, cancelled: 1, failed: 0 });
  });

  it("reads nothing by id for an item the working set holds", async () => {
    const ledger = ledgerOf();
    const { read } = door(ledger);
    const { readItem, asked } = byId(ledger);
    const result = await readWorkGraphPanel(read, { ...base, previous: null, keep: ["b"], readItem });
    expect(asked).toEqual([]);
    expect(result.kept).toEqual([]);
    expect(result.ledger.items.map((entry) => entry.id)).toEqual(["a", "b"]);
  });

  it("does not count the finished items again because a finished item is kept", async () => {
    const ledger = ledgerOf();
    const { read, calls } = door(ledger);
    const { readItem } = byId(ledger);
    const first = await readWorkGraphPanel(read, { ...base, previous: null });
    expect(calls.length).toBe(4);
    // The same working set, and now a person has a finished item open.
    const second = await readWorkGraphPanel(read, { ...base, previous: first.memory, keep: ["done"], readItem });
    expect(calls.length).toBe(5);
    expect(second.kept).toEqual(["done"]);
    // And at the next signal: one read of the items, one by id.
    await readWorkGraphPanel(read, { ...base, previous: second.memory, keep: ["done"], readItem });
    expect(calls.length).toBe(6);
  });

  it("asks once for an item the runtime does not give, for as long as it is asked for", async () => {
    const ledger = ledgerOf();
    const { read } = door(ledger);
    const { readItem, asked } = byId(ledger);
    const first = await readWorkGraphPanel(read, { ...base, previous: null, keep: ["gone"], readItem });
    expect(asked).toEqual(["gone"]);
    expect(first.kept).toEqual([]);
    expect([...(first.memory.unreadable ?? [])]).toEqual(["gone"]);
    // Still asked for: not read again.
    const second = await readWorkGraphPanel(read, { ...base, previous: first.memory, keep: ["gone"], readItem });
    expect(asked).toEqual(["gone"]);
    expect([...(second.memory.unreadable ?? [])]).toEqual(["gone"]);
    // No longer asked for: forgotten, so a later link to it is read anew.
    const third = await readWorkGraphPanel(read, { ...base, previous: second.memory, keep: [], readItem });
    expect([...(third.memory.unreadable ?? [])]).toEqual([]);
    await readWorkGraphPanel(read, { ...base, previous: third.memory, keep: ["gone"], readItem });
    expect(asked).toEqual(["gone", "gone"]);
  });

  it("skips an item whose read by id failed, and reads it again next time", async () => {
    const ledger = ledgerOf();
    const { read } = door(ledger);
    const failing = byId(ledger, { fail: true });
    const first = await readWorkGraphPanel(read, { ...base, previous: null, keep: ["done"], readItem: failing.readItem });
    expect(first.kept).toEqual([]);
    expect(first.ledger.items.map((entry) => entry.id)).toEqual(["a", "b"]);
    expect([...(first.memory.unreadable ?? [])]).toEqual([]);
    const working = byId(ledger);
    const second = await readWorkGraphPanel(read, { ...base, previous: first.memory, keep: ["done"], readItem: working.readItem });
    expect(second.kept).toEqual(["done"]);
  });

  it("keeps an item the page of every status lacks as well", async () => {
    // Three finished items updated most recently, and a page of two.
    const ledger = [item("new-1", "completed"), item("new-2", "completed"), item("old", "completed"), item("open")];
    const { read } = door(ledger);
    const { readItem, asked } = byId(ledger);
    const result = await readWorkGraphPanel(read, { limit: 2, finished: true, counts: "changed", previous: null, keep: ["old"], readItem });
    expect(asked).toEqual(["old"]);
    expect(result.ledger.items.map((entry) => entry.id).sort()).toEqual(["new-1", "new-2", "old", "open"]);
    expect(result.ledger.finishedHeld).toBe(true);
  });
});

describe("workGraphLedgerNotice", () => {
  it("says nothing while the working set fits one read", () => {
    expect(workGraphLedgerNotice({ truncated: false, total: null, liveTotal: 20, liveComplete: true, finishedHeld: false }, 20, 0)).toBe(null);
  });

  it("says how many open items are shown when more are open than one read returns", () => {
    expect(workGraphLedgerNotice({ truncated: true, total: null, liveTotal: 1500, liveComplete: false, finishedHeld: false }, 1000, 0))
      .toBe("Showing 1000 of 1500 open items: more are open than one read returns. The figures count the ones shown.");
    expect(workGraphLedgerNotice({ truncated: true, total: null, liveTotal: null, liveComplete: false, finishedHeld: false }, 1000, 0))
      .toBe("Showing the first 1000 open items; the runtime holds more. The figures count the ones shown.");
  });

  it("says which finished items are held once they are read", () => {
    expect(workGraphLedgerNotice({ truncated: true, total: 2000, liveTotal: 300, liveComplete: true, finishedHeld: true }, 1300, 1000))
      .toBe("Every open item is here, and the 1000 most recently updated of 1700 finished ones. The figures count the items here.");
  });
});

describe("readWorkGraphActivity", () => {
  const event = (seq: number): WorkGraphWireEvent => ({ seq, item_id: "a", kind: "item_updated", at: AT });
  type EventParams = { limit: number; after_seq?: number };
  function pages(answers: Array<WorkGraphEventsResult | null>) {
    const calls: EventParams[] = [];
    const read = async (params: EventParams) => {
      calls.push(params);
      return answers[calls.length - 1] ?? null;
    };
    return { read, calls };
  }
  const seqs = (events: WorkGraphWireEvent[]) => events.map((entry) => entry.seq);

  it("reads the newest window behind the snapshot's mark, newest first", async () => {
    const { read, calls } = pages([{ events: [event(301), event(302), event(303)], truncated: false }]);
    const activity = await readWorkGraphActivity(read, { highWaterMark: 303, limit: 200 });
    expect(calls).toEqual([{ limit: 200, after_seq: 103 }]);
    expect(seqs(activity.events)).toEqual([303, 302, 301]);
    expect(activity.cut).toBe(false);
    // It began behind the newest event, not at the start of the ledger.
    expect(activity.fromStart).toBe(false);
  });

  it("follows the cursor of a page that was cut", async () => {
    const { read, calls } = pages([
      { events: [event(101), event(102), event(103)], truncated: true, next_after_seq: 103 },
      { events: [event(104), event(105)], truncated: false },
    ]);
    const activity = await readWorkGraphActivity(read, { highWaterMark: 300, limit: 200 });
    expect(calls).toEqual([{ limit: 200, after_seq: 100 }, { limit: 200, after_seq: 103 }]);
    expect(seqs(activity.events)).toEqual([105, 104, 103, 102, 101]);
    expect(activity.cut).toBe(false);
  });

  it("says the read was cut when the pages it may read did not reach the end", async () => {
    const { read, calls } = pages([
      { events: [event(101)], truncated: true, next_after_seq: 101 },
      { events: [event(102)], truncated: true, next_after_seq: 102 },
      { events: [event(103)], truncated: false },
    ]);
    const activity = await readWorkGraphActivity(read, { highWaterMark: 300, limit: 200, maxPages: 2 });
    expect(calls.length).toBe(2);
    expect(seqs(activity.events)).toEqual([102, 101]);
    expect(activity.cut).toBe(true);
  });

  it("never reads a cut page without events as no activity", async () => {
    const { read, calls } = pages([{ events: [], truncated: true }]);
    const activity = await readWorkGraphActivity(read, { highWaterMark: 300, limit: 200 });
    expect(calls.length).toBe(1);
    expect(activity.events).toEqual([]);
    expect(activity.cut).toBe(true);
  });

  it("follows a cut page without events that names where to continue", async () => {
    const { read, calls } = pages([
      { events: [], truncated: true, next_after_seq: 180 },
      { events: [event(181)], truncated: false },
    ]);
    const activity = await readWorkGraphActivity(read, { highWaterMark: 300, limit: 200 });
    expect(calls).toEqual([{ limit: 200, after_seq: 100 }, { limit: 200, after_seq: 180 }]);
    expect(seqs(activity.events)).toEqual([181]);
    expect(activity.cut).toBe(false);
  });

  it("asks once more behind a full page from a runtime that does not say whether it cut", async () => {
    const { read, calls } = pages([
      { events: [event(1), event(2), event(3)] },
      { events: [] },
    ]);
    const activity = await readWorkGraphActivity(read, { highWaterMark: 3, limit: 3 });
    expect(calls).toEqual([{ limit: 3, after_seq: 0 }, { limit: 3, after_seq: 3 }]);
    expect(seqs(activity.events)).toEqual([3, 2, 1]);
    expect(activity.cut).toBe(false);
    // The window reaches back to the first event: the read is of the whole ledger.
    expect(activity.fromStart).toBe(true);
  });

  it("takes a short page from such a runtime as the whole window", async () => {
    const { read, calls } = pages([{ events: [event(1), event(2)] }]);
    const activity = await readWorkGraphActivity(read, { highWaterMark: 2, limit: 3 });
    expect(calls.length).toBe(1);
    expect(activity.cut).toBe(false);
  });

  it("reads from the start when the snapshot gave no mark, and no activity is no activity", async () => {
    const { read, calls } = pages([{ events: [], truncated: false }]);
    const activity = await readWorkGraphActivity(read, { highWaterMark: null, limit: 200 });
    expect(calls).toEqual([{ limit: 200 }]);
    expect(activity.events).toEqual([]);
    expect(activity.cut).toBe(false);
    expect(activity.fromStart).toBe(true);
  });

  it("takes no answer as activity that was not read, never as none", async () => {
    const { read } = pages([null]);
    const activity = await readWorkGraphActivity(read, { highWaterMark: 10, limit: 200 });
    expect(activity.events).toEqual([]);
    expect(activity.cut).toBe(true);
  });
});
