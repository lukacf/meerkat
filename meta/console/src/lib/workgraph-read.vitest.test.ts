import { describe, expect, it } from "vitest";
import { buildWorkGraphModel } from "./workgraph-layout";

import type { WorkGraphEventsResult, WorkGraphSnapshotResult, WorkGraphWireEvent, WorkGraphWireItem } from "../types";
import {
  WORKGRAPH_COUNT_AGE_MS,
  type WorkGraphPanelRead,
  readWorkGraphActivity,
  readWorkGraphLedger,
  readWorkGraphPanel,
  readWorkGraphWorkingSet,
  workGraphItemReadRefused,
  workGraphLedgerNotice,
} from "./workgraph-read";

// What the WorkGraph panel reads. By default the working set alone (open, in
// progress and blocked items), with the finished ones counted by the runtime
// and not sent. Once a person asks for finished items: a window of every
// status, and, only when that window was cut, the working set in a read of its
// own, so a long history never pushes open work out of the panel. The
// ledger's events are read when a person asks for the activity, never with
// the items.

const AT = "2026-11-18T09:00:00Z";
const item = (id: string, status = "open"): WorkGraphWireItem => ({ id, title: id, status, revision: 1, created_at: AT, updated_at: AT });

type Params = { include_terminal?: boolean; limit: number; statuses?: string[]; cursor?: string };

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

/// The two reads that count finished items, each for no item: every item
/// of every status, and the failed ones.
const COUNT_READS: Params[] = [
  { include_terminal: true, limit: 0 },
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

  it("does not show an old Ready answer at a later mark that no longer has the open item", async () => {
    const history = {
      captured_at: AT, event_high_water_mark: 40, total_items: 3, truncated: true,
      items: [item("A"), item("done", "completed")], ready_item_ids: ["A"],
    };
    const gateway = reader([history, {
      captured_at: "2026-11-18T09:00:01Z", event_high_water_mark: 41, total_items: 0,
      items: [], ready_item_ids: [], truncated: false,
    }]);
    const ledger = await readWorkGraphLedger(gateway.read, 2);
    expect(ledger.capturedAt).toBe(AT);
    expect(ledger.eventHighWaterMark).toBe(40);
    expect(ledger.items).toEqual(history.items);
    expect(ledger.readyItemIds).toEqual(["A"]);
    expect(ledger).toMatchObject({ moved: true, liveComplete: false, liveTotal: null });
    expect(workGraphLedgerNotice(ledger, 2, 1)).toContain("Refresh");
    expect(gateway.calls).toHaveLength(2);
  });

  it("keeps a partial history at its own capture time if a missing open item's gate passes", async () => {
    const at = "2026-11-18T09:00:01Z";
    const history = {
      captured_at: AT, event_high_water_mark: 40, total_items: 4, truncated: true,
      items: [{ ...item("A"), not_before: at }], ready_item_ids: [],
    };
    const gateway = reader([history, {
      captured_at: at, event_high_water_mark: 40, total_items: 3, truncated: true,
      items: [item("B")], ready_item_ids: ["B"],
    }]);
    const ledger = await readWorkGraphLedger(gateway.read, 1);
    expect(ledger.capturedAt).toBe(AT);
    expect(ledger.items).toEqual(history.items);
    expect(ledger.readyItemIds).toEqual([]);
    expect(ledger).toMatchObject({ moved: true, liveComplete: false, liveTotal: null });
    expect(buildWorkGraphModel(ledger).items.get("A")?.waitsUnseen).toBe(false);
  });

  it("joins history-only open rows when the partial working set is still in their window", async () => {
    const gateway = reader([{
      captured_at: AT, event_high_water_mark: 40, total_items: 4, truncated: true,
      items: [{ ...item("A"), not_before: "2026-11-18T09:00:02Z" }], ready_item_ids: [],
    }, {
      captured_at: "2026-11-18T09:00:01Z", event_high_water_mark: 40, total_items: 3, truncated: true,
      items: [item("B")], ready_item_ids: ["B"],
    }]);
    const ledger = await readWorkGraphLedger(gateway.read, 1);
    expect(ledger.items.map(row => row.id)).toEqual(["A", "B"]);
    expect(ledger.readyItemIds).toEqual(["B"]);
    expect(ledger).toMatchObject({ moved: false, liveComplete: false, liveTotal: 3 });
    expect(gateway.calls).toHaveLength(2);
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
    // Every item (1,020) less the unfinished ones the first read counted.
    expect(result.finishedCounts).toEqual({ total: 1000, failed: countOf(ledger, "failed") });
    expect(countOf(ledger, "failed")).toBeGreaterThan(0);
  });

  it("publishes only after checking page links, readiness and open drawers, and retries a failed count", async () => {
    const scope = { event_high_water_mark: 7, total_items: 2 };
    const first = { ...scope, items: [item("a")], ready_item_ids: [], truncated: true, next_cursor: "next" };
    const edges = [{ from_id: "b", to_id: "a", kind: "blocks" }];
    const second = { ...scope, items: [item("b")], ready_item_ids: ["b"], edges, truncated: false };
    const all = { ...scope, total_items: 10 };
    const gateway = reader([first, second, all, new Error("count failed"), first, second, all, scope]);
    let published = 0;
    const options = {
      limit: 1, finished: false, counts: "changed" as const, keep: ["gone"], readItem: async () => null,
      onInitialWorkingSet: (rows: WorkGraphPanelRead) => {
        published++;
        expect(gateway.calls).toHaveLength(2);
        expect(rows.ledger.edges).toEqual(edges);
        expect(rows.ledger.readyItemIds).toEqual(["b"]);
        expect(rows.memory.unreadable).toEqual(new Set(["gone"]));
        expect(rows.finishedCounts).toBeNull();
      },
    };
    const initial = await readWorkGraphPanel(gateway.read, { ...options, previous: null });
    expect(initial.finishedCounts).toBeNull();
    expect(initial.ledger.items.map(row => row.id)).toEqual(["a", "b"]);
    const next = await readWorkGraphPanel(gateway.read, { ...options, previous: initial.memory });
    expect(next.finishedCounts).toEqual({ total: 8, failed: 2 });
    expect(published).toBe(1);
  });

  it("never attaches a count from another scope or revision to the working set", async () => {
    const scope = { realm_id: "realm", namespace: "tasks", event_high_water_mark: 7 };
    const live = { ...scope, items: [item("a")], total_items: 1 };
    const all = { ...scope, total_items: 8 };
    const failed = { ...scope, total_items: 2 };
    const options = { limit: 1000, finished: false, counts: "changed", previous: null } as const;
    for (const mismatch of [
      { realm_id: "other" }, { namespace: "other" }, { all_namespaces: true },
      { event_high_water_mark: 8 }, { event_high_water_mark: undefined },
      { changed_since_anchor: true }, { anchor_event_seq: 6 },
    ]) {
      for (const answers of [[live, { ...all, ...mismatch }], [live, all, { ...failed, ...mismatch }]]) {
        const gateway = reader(answers);
        const result = await readWorkGraphPanel(gateway.read, options);
        expect(gateway.calls).toHaveLength(answers.length);
        expect(result.ledger.items).toEqual(live.items);
        expect(result.finishedCounts).toBeNull();
        expect(result.memory.countedIds).toBeNull();
      }
    }
    const first = await readWorkGraphPanel(reader([live, all, failed]).read, options);
    const other = reader([live, { ...all, total_items: 11 }, failed].map(answer => ({ ...answer, namespace: "other" })));
    const next = await readWorkGraphPanel(other.read, { ...options, previous: first.memory });
    expect(next.finishedCounts).toEqual({ total: 10, failed: 2 });
  });

  it("counts the finished items again only when an item joined or left the working set", async () => {
    const ledger = history();
    const { read, calls } = door(ledger);
    const options = { limit: 1000, finished: false, counts: "changed" } as const;
    const first = await readWorkGraphPanel(read, { ...options, previous: null });
    expect(calls.length).toBe(3);

    // An item changed and none joined or left: one read, and the counts stand.
    ledger[1000] = { ...ledger[1000], status: "blocked", revision: 2 };
    const second = await readWorkGraphPanel(read, { ...options, previous: first.memory });
    expect(calls.length).toBe(4);
    expect(calls[3]).toEqual({ limit: 1000 });
    expect(second.ledger.items.find((entry) => entry.id === "open-0")?.status).toBe("blocked");
    expect(second.finishedCounts).toEqual(first.finishedCounts);

    // An item finished: it left the working set, so the counts are read again.
    ledger[1001] = { ...ledger[1001], status: "completed", revision: 2 };
    const third = await readWorkGraphPanel(read, { ...options, previous: second.memory });
    expect(calls.length).toBe(7);
    expect(third.ledger.items.length).toBe(19);
    expect(third.finishedCounts!.total).toBe(first.finishedCounts!.total + 1);

    // An item was created: it joined the working set.
    ledger.push(item("new"));
    const fourth = await readWorkGraphPanel(read, { ...options, previous: third.memory });
    expect(calls.length).toBe(10);
    expect(fourth.ledger.items.length).toBe(20);

    // Nothing changed: one read.
    await readWorkGraphPanel(read, { ...options, previous: fourth.memory });
    expect(calls.length).toBe(11);
  });

  it("counts the finished items for a person's own refresh whatever changed", async () => {
    const { read, calls } = door(history());
    const first = await readWorkGraphPanel(read, { limit: 1000, finished: false, counts: "changed", previous: null });
    await readWorkGraphPanel(read, { limit: 1000, finished: false, counts: "always", previous: first.memory });
    expect(calls.length).toBe(6);
    expect(calls.slice(4)).toEqual(COUNT_READS);
  });

  it("counts the finished items again once the last count is as old as the age it is given, and not sooner", async () => {
    expect(WORKGRAPH_COUNT_AGE_MS).toBe(60_000);
    const ledger = [item("a"), item("done", "completed")];
    const { read, calls } = door(ledger);
    let now = 1_000_000;
    const base = { limit: 1000, finished: false, counts: "changed", now: () => now } as const;
    const first = await readWorkGraphPanel(read, { ...base, previous: null, countsOlderThanMs: WORKGRAPH_COUNT_AGE_MS });
    expect(calls.length).toBe(3);
    expect(first.memory.countedAt).toBe(1_000_000);

    // An item is created and finished between two reads: it never joins
    // the working set as the panel sees it, so nothing says to count.
    ledger.push(item("quick", "completed"));
    now += 59_000;
    const second = await readWorkGraphPanel(read, { ...base, previous: first.memory, countsOlderThanMs: WORKGRAPH_COUNT_AGE_MS });
    expect(calls.length).toBe(4);
    expect(second.finishedCounts).toEqual({ total: 1, failed: 0 });
    expect(second.memory.countedAt).toBe(1_000_000);

    // A minute after the count: counted again, and the item is in it.
    now += 1_000;
    const third = await readWorkGraphPanel(read, { ...base, previous: second.memory, countsOlderThanMs: WORKGRAPH_COUNT_AGE_MS });
    expect(calls.length).toBe(7);
    expect(calls.slice(5)).toEqual(COUNT_READS);
    expect(third.finishedCounts).toEqual({ total: 2, failed: 0 });
    expect(third.memory.countedAt).toBe(1_060_000);

    // The age runs from that count.
    now += 59_000;
    await readWorkGraphPanel(read, { ...base, previous: third.memory, countsOlderThanMs: WORKGRAPH_COUNT_AGE_MS });
    expect(calls.length).toBe(8);

    // A refresh that is given no age counts for no age, however old the count.
    now += 600_000;
    const fifth = await readWorkGraphPanel(read, { ...base, previous: third.memory });
    expect(calls.length).toBe(9);
    expect(fifth.memory.countedAt).toBe(1_060_000);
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
    expect(calls.slice(3)).toEqual([{ include_terminal: true, limit: 1000 }]);
    expect(shown.ledger.items.map((entry) => entry.id)).toEqual(["a", "b", "c"]);
    expect(shown.ledger.finishedHeld).toBe(true);
    expect(shown.finishedCounts).toBe(null);
    // Back to the default: the counts are read again.
    const hidden = await readWorkGraphPanel(read, { limit: 1000, finished: false, counts: "changed", previous: shown.memory });
    expect(calls.length).toBe(7);
    expect(hidden.ledger.items.map((entry) => entry.id)).toEqual(["a"]);
    expect(hidden.finishedCounts).toEqual({ total: 2, failed: 1 });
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
    expect(result.finishedCounts).toEqual({ total: 2, failed: 0 });
  });

  it("does not infer readiness for a by-id item or its cached copy", async () => {
    const ledger = [item("first"), item("outside")];
    for (const ready_item_ids of [[], undefined]) {
      const { read } = door(ledger);
      const snapshot = async (params: Params) => ({ ...await read(params), ready_item_ids });
      const options = { ...base, limit: 1, keep: ["outside"] };
      const first = await readWorkGraphPanel(snapshot, {
        ...options, previous: null, readItem: byId(ledger).readItem,
      });
      const later = await readWorkGraphPanel(snapshot, {
        ...options, previous: first.memory, readItem: byId(ledger, { fail: true }).readItem,
      });
      expect(first.kept).toEqual(["outside"]);
      expect(later.kept).toEqual([]);
      for (const result of [first, later]) {
        const model = buildWorkGraphModel(result.ledger);
        expect(model.items.get("first")).toMatchObject({ ready: !ready_item_ids, waitsUnseen: !!ready_item_ids });
        expect(model.items.get("outside")).toMatchObject({ ready: false, waitsUnseen: false });
      }
    }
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
    expect(calls.length).toBe(3);
    // The same working set, and now a person has a finished item open.
    const second = await readWorkGraphPanel(read, { ...base, previous: first.memory, keep: ["done"], readItem });
    expect(calls.length).toBe(4);
    expect(second.kept).toEqual(["done"]);
    // And at the next signal: one read of the items, one by id.
    await readWorkGraphPanel(read, { ...base, previous: second.memory, keep: ["done"], readItem });
    expect(calls.length).toBe(5);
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

  it("keeps the copy an earlier read by id gave when a later read of the item fails", async () => {
    const ledger = ledgerOf();
    const { read } = door(ledger);
    const working = byId(ledger);
    const first = await readWorkGraphPanel(read, { ...base, previous: null, keep: ["done"], readItem: working.readItem });
    expect(first.kept).toEqual(["done"]);

    // The read of the item fails: that says nothing about the item, so the
    // copy the earlier read gave stays among the items.
    const failing = byId(ledger, { fail: true });
    const second = await readWorkGraphPanel(read, { ...base, previous: first.memory, keep: ["done"], readItem: failing.readItem });
    expect(failing.asked).toEqual(["done"]);
    expect(second.kept).toEqual([]);
    expect(second.ledger.items.map((entry) => entry.id)).toEqual(["a", "b", "done"]);
    expect([...(second.memory.unreadable ?? [])]).toEqual([]);
    // It stays through a second failure, and a read that answers replaces it.
    const third = await readWorkGraphPanel(read, { ...base, previous: second.memory, keep: ["done"], readItem: failing.readItem });
    expect(third.ledger.items.map((entry) => entry.id)).toEqual(["a", "b", "done"]);
    const changed = ledger.map((entry) => (entry.id === "done" ? { ...entry, revision: 9 } : entry));
    const fourth = await readWorkGraphPanel(read, { ...base, previous: third.memory, keep: ["done"], readItem: byId(changed).readItem });
    expect(fourth.kept).toEqual(["done"]);
    expect(fourth.ledger.items.find((entry) => entry.id === "done")?.revision).toBe(9);

    // The runtime's refusal is its word about the item: the copy goes.
    const refusing = async () => null;
    const fifth = await readWorkGraphPanel(read, { ...base, previous: fourth.memory, keep: ["done"], readItem: refusing });
    expect(fifth.ledger.items.map((entry) => entry.id)).toEqual(["a", "b"]);
    expect([...(fifth.memory.unreadable ?? [])]).toEqual(["done"]);

    // A copy nobody asks for any longer is not carried either.
    const sixth = await readWorkGraphPanel(read, { ...base, previous: fourth.memory, keep: [], readItem: failing.readItem });
    expect(sixth.ledger.items.map((entry) => entry.id)).toEqual(["a", "b"]);
    const seventh = await readWorkGraphPanel(read, { ...base, previous: sixth.memory, keep: ["done"], readItem: failing.readItem });
    expect(seventh.ledger.items.map((entry) => entry.id)).toEqual(["a", "b"]);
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

describe("workGraphItemReadRefused", () => {
  /// An error as the console transport throws it for an answered JSON-RPC error.
  const answered = (code: number, data?: Record<string, unknown>) =>
    Object.assign(new Error("answered"), { rpcError: { code, message: "answered", ...(data ? { data } : {}) } });

  it("takes the WorkGraph's own refusal as its word that the item is not there for this caller", () => {
    // What the door answers an id no item holds, and an item the caller is
    // not shown: one answer for both.
    const detail = "work item work_1 not found in realm 'realm-1' namespace 'default'";
    expect(workGraphItemReadRefused(answered(-32000, { kind: "workgraph_error", detail }))).toBe(true);
    // No access to the WorkGraph at all.
    expect(workGraphItemReadRefused(answered(-32030, { kind: "access_denied" }))).toBe(true);
  });

  it("takes every other answered error, and a failure with no answer, as a read that failed", () => {
    const failures: unknown[] = [
      // A gateway fault shares the code and has another kind, or none.
      answered(-32000),
      answered(-32000, { kind: "internal" }),
      answered(-32000, { detail: "work item work_1 not found" }),
      // The WorkGraph is not there to ask.
      answered(-32041, { kind: "workgraph_unavailable" }),
      answered(-32601),
      answered(-32603),
      answered(-32602, { kind: "workgraph_error" }),
      // No answer: the transport failed.
      new Error("Failed to fetch"),
      Object.assign(new Error("bad gateway"), { httpStatus: 502 }),
      null,
      undefined,
      "work item work_1 not found",
    ];
    for (const failure of failures) expect(workGraphItemReadRefused(failure), String(failure)).toBe(false);
  });
});

describe("workGraphLedgerNotice", () => {
  it("says nothing while the working set fits one read", () => {
    expect(workGraphLedgerNotice({ truncated: false, total: null, liveTotal: 20, liveComplete: true, finishedHeld: false }, 20, 0)).toBe(null);
  });

  it("says how many open items are shown when more are open than one read returns", () => {
    expect(workGraphLedgerNotice({ truncated: true, total: null, liveTotal: 1500, liveComplete: false, finishedHeld: false }, 1000, 0))
      .toBe("Showing 1,000 of 1,500 open items. Counts and search cover loaded items.");
    expect(workGraphLedgerNotice({ truncated: true, total: null, liveTotal: null, liveComplete: false, finishedHeld: false }, 1000, 0))
      .toBe("Showing the first 1,000 open items. Counts and search cover loaded items.");
  });

  it("says which finished items are held once they are read", () => {
    expect(workGraphLedgerNotice({ truncated: true, total: 2000, liveTotal: 300, liveComplete: true, finishedHeld: true }, 1300, 1000))
      .toBe("All open items and 1,000 of 1,700 finished items loaded. Counts and search cover loaded items.");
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
describe("WorkGraph snapshot cursors", () => {
  const page: WorkGraphSnapshotResult = {
    captured_at: AT, anchor_event_seq: 42, event_high_water_mark: 42, total_items: 3,
    items: [item("open"), item("done", "completed")],
    edges: [{ from_id: "done", to_id: "open", kind: "blocks" }], ready_item_ids: ["open"],
    truncated: true, next_cursor: "opaque position 1",
  };
  const last: WorkGraphSnapshotResult = {
    captured_at: AT, anchor_event_seq: 42, event_high_water_mark: 42, total_items: 3,
    items: [item("failed", "failed")], ready_item_ids: [],
    edges: [{ from_id: "failed", to_id: "done", kind: "related" }],
    attention: [{ binding_id: "older", work_ref: { item_id: "failed" } }],
    truncated: false, changed_since_anchor: false,
  };

  it("uses the second read to recover older failures, bindings and edges across the page boundary", async () => {
    const { read, calls } = reader([page, last]);
    const result = await readWorkGraphPanel(read, { limit: 2, finished: true, counts: "changed", previous: null });
    expect(calls).toEqual([
      { include_terminal: true, limit: 2 },
      { include_terminal: true, limit: 2, cursor: "opaque position 1" },
    ]);
    expect(result.ledger.items.map(row => row.id)).toEqual(["open", "done", "failed"]);
    expect(result.ledger.edges).toEqual([...page.edges!, ...last.edges!]);
    expect(result.ledger.attention).toEqual(last.attention);
    expect(result.ledger.readyItemIds).toEqual(["open"]);
    expect(result.ledger.liveTotal).toBe(1);
    expect(result.ledger.truncated).toBe(false);
  });

  it("keeps ordinary reads bounded and walks a deeper window on request, preserving readiness", async () => {
    const pages = Array.from({ length: 3 }, (_, i) => ({
      items: [item("task-" + i)], total_items: 3, truncated: i < 2,
      next_cursor: i < 2 ? "position-" + (i + 1) : undefined, ready_item_ids: ["task-" + i],
    }));
    const door = reader(pages);
    const limited = await readWorkGraphWorkingSet(door.read, 1);
    expect(door.calls).toEqual([{ limit: 1 }, { limit: 1, cursor: "position-1" }]);
    expect(limited.more).toBe(true);
    expect(limited.liveComplete).toBe(false);
    expect(limited.readyItemIds).toEqual(["task-0", "task-1"]);
    const all = await readWorkGraphWorkingSet(reader(pages).read, 1, 4);
    expect(all.more).toBe(false);
    expect(all.liveComplete).toBe(true);
    expect(all.readyItemIds).toEqual(["task-0", "task-1", "task-2"]);
  });

  const openPages = Array.from({ length: 5 }, (_, i) => ({
    ...page, namespace: "issues", total_items: 5,
    items: [item("task-" + i)], ready_item_ids: ["task-" + i],
    edges: i ? [{ from_id: "task-0", to_id: "task-" + i, kind: "related" }] : [],
    truncated: i < 4, next_cursor: i < 4 ? "position-" + (i + 1) : undefined,
  }));
  const openRead = { limit: 1, finished: false, counts: "changed", previous: null } as const;
  const counts = [15, 2].map(total_items => ({ namespace: "issues", event_high_water_mark: 42, total_items }));

  const gate = "2026-11-18T09:00:10Z";
  const gatedPage = { ...page, items: [{ ...item("open"), not_before: gate }, item("done", "completed")], ready_item_ids: [] };
  const later = { ...last, captured_at: gate };

  it.each(["not_before", "due_at", "snoozed_until", "lease"] as const)(
    "rechecks an earlier page when %s passes during a fresh read without a ledger event",
    async field => {
      const row = field === "lease"
        ? { ...item("open", "in_progress"), claim: { lease_expires_at: gate } }
        : { ...item("open"), [field]: gate };
      const first = { ...gatedPage, items: [row, item("done", "completed")] };
      const fresh = { ...first, captured_at: gate, ready_item_ids: ["open"] };
      const gateway = reader([first, later, fresh, later]);
      const ledger = await readWorkGraphLedger(gateway.read, 2);
      expect(ledger.readyItemIds).toEqual(["open"]);
      expect(buildWorkGraphModel(ledger).items.get("open")).toMatchObject({ ready: true, waitsUnseen: false });
      expect(ledger.truncated).toBe(false);
      expect(gateway.calls.map(request => request.cursor)).toEqual([undefined, page.next_cursor, undefined, page.next_cursor]);
    },
  );

  it("checks gates on middle pages, including pages added after resuming", async () => {
    const middle = { ...openPages[2], items: [{ ...item("task-2"), snoozed_until: gate }], ready_item_ids: [] };
    const end = { ...openPages[3], captured_at: gate };
    const fresh = openPages.slice(0, 4).map(row => ({ ...row, captured_at: gate }));
    const first = await readWorkGraphPanel(reader([...openPages.slice(0, 2), ...counts]).read, openRead);
    const gateway = reader([middle, end, ...fresh, ...counts]);
    const next = await readWorkGraphPanel(gateway.read, {
      ...openRead, previous: first.memory, extend: true, maxPages: 4,
    });
    expect(next.ledger.readyItemIds).toContain("task-2");
    expect(gateway.calls[2]).toEqual({ limit: 1 });
    expect(next.ledger.more).toBe(true);
  });

  it("stops after one restart if the clock keeps crossing gates, without mixing answers", async () => {
    const gateway = reader([gatedPage, later, gatedPage, later]);
    const result = await readWorkGraphWorkingSet(gateway.read, 2);
    expect(result).toMatchObject({ moved: true, more: false, truncated: true, liveComplete: false, capturedAt: AT });
    expect(result.items).toEqual(gatedPage.items);
    expect(result.edges).toEqual(gatedPage.edges);
    expect(result.readyItemIds).toEqual([]);
    expect(buildWorkGraphModel(result).items.get("open")?.waitsUnseen).toBe(false);
    expect(gateway.calls).toHaveLength(4);
  });

  it("does not re-read gates already observed on their own page or still ahead of the last", async () => {
    const future = { ...gatedPage, items: [{ ...item("open"), due_at: "2026-11-18T09:00:11Z" }, item("done", "completed")] };
    const observed = { ...later, items: [{ ...item("older"), not_before: gate }], ready_item_ids: ["older"] };
    const gateway = reader([future, observed]);
    const result = await readWorkGraphLedger(gateway.read, 2);
    expect(gateway.calls).toHaveLength(2);
    expect(result.readyItemIds).toEqual(["older"]);
    expect(result.capturedAt).toBe(gate);
  });

  it("carries the earliest gate over unchanged pages and propagates a refusal on retry", async () => {
    const first = { ...openPages[0], items: [{ ...item("task-0"), due_at: gate }], ready_item_ids: [] };
    const middle = { ...openPages[1], captured_at: "2026-11-18T09:00:09Z" };
    const third = { ...openPages[2], captured_at: gate };
    const gateway = reader([first, middle, third, new Error("refused")]);
    await expect(readWorkGraphWorkingSet(gateway.read, 1, 5)).rejects.toThrow("refused");
    expect(gateway.calls.map(request => request.cursor)).toEqual([undefined, "position-1", "position-2", undefined]);
  });

  it("keeps a verified prefix when a later gate changes on the second attempt", async () => {
    const middle = { ...openPages[1], items: [{ ...item("task-1"), snoozed_until: gate }], ready_item_ids: [] };
    const firstTry = [openPages[0], middle, { ...openPages[2], captured_at: gate }];
    const gateway = reader([...firstTry, ...firstTry, ...counts]);
    const partial = await readWorkGraphPanel(gateway.read, { ...openRead, maxPages: 5 });
    expect(partial.ledger.items.map(row => row.id)).toEqual(["task-0", "task-1"]);
    expect(partial.ledger.moved).toBe(true);
    expect(partial.ledger.more).toBe(false);
    expect(partial.memory.prefix).toBeUndefined();
    expect(partial.ledger.readyItemIds).toEqual(["task-0"]);
  });

  it("does not mix a timed first page with an undated gate on the next page", async () => {
    const undated = { ...last, captured_at: undefined, items: [{ ...item("older"), due_at: gate }] };
    const gateway = reader([page, undated, page, undated]);
    const partial = await readWorkGraphWorkingSet(gateway.read, 2);
    expect(partial.moved).toBe(true);
    expect(partial.liveComplete).toBe(false);
    expect(partial.items).toEqual(page.items);
  });

  it("extends only the original open pages, with no replay, count reads or separately held rows", async () => {
    const gateway = reader([...openPages.slice(0, 2), ...counts, ...openPages.slice(2)]);
    const initial = await readWorkGraphPanel(gateway.read, {
      ...openRead, keep: ["old"], readItem: async id => item(id, "completed"),
    });
    expect(initial.kept).toEqual(["old"]);
    const next = await readWorkGraphPanel(gateway.read, {
      ...openRead, extend: true, maxPages: 4, previous: initial.memory,
    });
    expect(next.ledger.items).toHaveLength(4);
    expect(next.ledger.more).toBe(true);
    const all = await readWorkGraphPanel(gateway.read, {
      ...openRead, extend: true, maxPages: 6, previous: next.memory,
    });
    expect(gateway.calls).toEqual([
      { limit: 1 }, { limit: 1, cursor: "position-1" }, ...COUNT_READS,
      ...[2, 3, 4].map(position => ({ limit: 1, cursor: "position-" + position })),
    ]);
    expect(all.ledger.readyItemIds).toEqual(openPages.flatMap(row => row.ready_item_ids));
    expect(all.ledger.edges).toEqual(openPages.flatMap(row => row.edges));
    expect(all.memory.countedIds).toEqual(new Set(all.ledger.readyItemIds));
    expect(all.memory.prefix).toBeUndefined();
    expect(all.finishedCounts).toEqual({ total: 10, failed: 2 });
  });

  it("resumes a history without appending its separate open query twice", async () => {
    const live = { ...page, items: [item("open")], total_items: 1, truncated: false };
    const gateway = reader([page, live, { ...last, total_items: 1 }, last]);
    const initial = await readWorkGraphPanel(gateway.read, { ...openRead, limit: 2, finished: true, maxPages: 1 });
    const all = await readWorkGraphPanel(gateway.read, {
      ...openRead, limit: 2, finished: true, extend: true, maxPages: 3, previous: initial.memory,
    });
    expect(gateway.calls.slice(3)).toEqual([{ include_terminal: true, limit: 2, cursor: "opaque position 1" }]);
    expect(all.ledger.items.map(row => row.id)).toEqual(["open", "done", "failed"]);
    expect(all.ledger.edges).toEqual([...page.edges!, ...last.edges!]);
    expect(all.ledger.truncated).toBe(false);
  });

  it("starts over for a refresh, a different request, a moved cursor or a crossed clock gate", async () => {
    const a = { ...openPages[0], items: [{
      ...item("task-0", "in_progress"), claim: { lease_expires_at: "2026-11-18T09:00:10Z" },
    }] };
    const initial = await readWorkGraphPanel(reader([a, openPages[1], ...counts]).read, openRead);
    const extend = { ...openRead, extend: true, maxPages: 4, previous: initial.memory };
    const reset = { ...openPages[0], items: [item("fresh")], total_items: 1, truncated: false };
    for (const change of [{ extend: false }, { limit: 2 }, { finished: true }, { counts: "always" as const }]) {
      const gateway = reader([reset, ...counts]);
      const result = await readWorkGraphPanel(gateway.read, { ...extend, ...change });
      expect(gateway.calls[0].cursor).toBeUndefined();
      expect(result.ledger.items).toEqual(reset.items);
    }
    for (const invalid of [
      { changed_since_anchor: true }, { event_high_water_mark: 43 }, { event_high_water_mark: undefined },
      { namespace: "another team" }, { total_items: 6 }, { next_cursor: "position-1" },
      { captured_at: "2026-11-18T09:00:15Z", truncated: false },
    ]) {
      const gateway = reader([{ ...openPages[2], ...invalid }, reset, ...counts]);
      const result = await readWorkGraphPanel(gateway.read, extend);
      expect(gateway.calls.slice(0, 2)).toEqual([{ limit: 1, cursor: "position-2" }, { limit: 1 }]);
      expect(result.ledger.items).toEqual(reset.items);
    }
    const denied = reader([new Error("refused")]);
    await expect(readWorkGraphPanel(denied.read, extend)).rejects.toThrow("refused");
    expect(denied.calls).toHaveLength(1);
  });

  it("does not give an earlier Ready result a later clock across a time gate", async () => {
    for (const field of [
      { not_before: gate }, { snoozed_until: gate }, { due_at: gate },
      { status: "in_progress", claim: { lease_expires_at: gate } },
    ]) {
      const first = { ...openPages[0], items: [{ ...item("task-0"), ...field }], ready_item_ids: [] };
      const second = { ...openPages[1], captured_at: gate };
      const gateway = reader([first, second, first, second]);
      const result = await readWorkGraphWorkingSet(gateway.read, 1);
      expect(gateway.calls).toHaveLength(4);
      expect(result.capturedAt).toBe(AT);
      expect(result.items).toEqual(first.items);
      expect(result.readyItemIds).toEqual([]);
      expect(result.moved).toBe(true);
      expect(result.more).toBe(false);
      expect(result.liveComplete).toBe(false);
    }
  });

  it("keeps paging when the server clock advances within the same readiness window", async () => {
    const after = new Date(Date.parse(gate) + 1000).toISOString();
    const first = { ...openPages[0], total_items: 2, items: [{ ...item("task-0"), not_before: after }], ready_item_ids: [] };
    const second = { ...openPages[1], total_items: 2, captured_at: gate, truncated: false };
    const gateway = reader([first, second]);
    const result = await readWorkGraphWorkingSet(gateway.read, 1);
    expect(gateway.calls).toHaveLength(2);
    expect(result.readyItemIds).toEqual(["task-1"]);
    expect(result.capturedAt).toBe(gate);
    expect(result.liveComplete).toBe(true);
    expect(result.moved).toBe(false);
  });

  it("checks every earlier page, not just the first or the most recent", async () => {
    const before = new Date(Date.parse(gate) - 1000).toISOString();
    const second = { ...openPages[1], items: [{ ...item("task-1"), not_before: gate }], ready_item_ids: [] };
    const third = { ...openPages[2], captured_at: before };
    const attempt = [openPages[0], second, third, { ...openPages[3], captured_at: gate }];
    const gateway = reader([...attempt, ...attempt]);
    const result = await readWorkGraphWorkingSet(gateway.read, 1, 4);
    expect(result.items.map(row => row.id)).toEqual(["task-0", "task-1", "task-2"]);
    expect(result.capturedAt).toBe(before);
    expect(result.readyItemIds).toEqual(["task-0", "task-2"]);
    expect(result.moved).toBe(true);
    expect(gateway.calls).toHaveLength(8);
  });

  it("does not redate a history-only open item when the open walk stops at another gate", async () => {
    const at = (seconds: number) => new Date(Date.parse(AT) + seconds * 1000).toISOString();
    const timed = (id: string, seconds: number) => ({ ...item(id), not_before: at(seconds) });
    const newest = { ...openPages[0], items: [timed("B", 4), timed("C", 6)], ready_item_ids: [] };
    const older = { ...openPages[1], items: [timed("A", 2), timed("D", 9)], ready_item_ids: [], captured_at: at(1), edges: [] };
    // B opens on the first walk, C on the retry. A only occurs on the
    // discarded second pages. Its answer in history is still from t1.
    const gateway = reader([
      newest, older,
      { ...newest, total_items: 4, captured_at: at(3) },
      { ...older, total_items: 4, captured_at: at(4), truncated: false, ready_item_ids: ["A"] },
      { ...newest, total_items: 4, captured_at: at(5), ready_item_ids: ["B"] },
      { ...older, total_items: 4, captured_at: at(6), truncated: false, ready_item_ids: ["A"] },
    ]);
    const result = await readWorkGraphLedger(gateway.read, 2);
    expect(gateway.calls).toHaveLength(6);
    expect(result.capturedAt).toBe(at(1));
    expect(result.items.map(row => row.id)).toEqual(["B", "C", "A", "D"]);
    expect(result.readyItemIds).toEqual([]);
    expect(buildWorkGraphModel(result).items.get("A")?.waitsUnseen).toBe(false);
    expect(result.liveComplete).toBe(false);
    expect(result.moved).toBe(true);
    expect(result.more).not.toBe(true);
  });

  it("does not invent a wait for a selection kept outside the snapshot after two clock changes", async () => {
    const at = (seconds: number) => new Date(Date.parse(AT) + seconds * 1000).toISOString();
    const history = (i: number) => ({
      ...openPages[i], captured_at: at(i), total_items: 10, edges: [], ready_item_ids: [],
      items: [1, 2, 3].map(n => item(`done-${i}-${n}`, "completed")),
    });
    const live = {
      ...openPages[0], total_items: 4, captured_at: at(3), ready_item_ids: ["A"],
      items: [item("A"), { ...item("B"), not_before: at(4) }, { ...item("C"), not_before: at(6) }],
    };
    const tail = {
      ...openPages[1], total_items: 4, truncated: false, next_cursor: undefined,
      items: [item("D")], edges: [], ready_item_ids: ["D"],
    };
    const gateway = reader([
      history(0), history(1), live, { ...tail, captured_at: at(4) },
      { ...live, captured_at: at(5), ready_item_ids: ["A", "B"] }, { ...tail, captured_at: at(6) },
    ]);
    const { ledger, kept } = await readWorkGraphPanel(gateway.read, {
      ...openRead, finished: true, limit: 3, maxPages: 2, keep: ["A"], readItem: async id => item(id),
    });
    expect(gateway.calls).toHaveLength(6);
    expect(ledger.moved).toBe(true);
    expect(ledger.capturedAt).toBe(at(1));
    expect(ledger.readyItemIds).toEqual([]);
    expect(kept).toEqual(["A"]);
    expect(buildWorkGraphModel(ledger).items.get("A")).toMatchObject({ ready: false, waitsUnseen: false });
  });

  it("still asks for older open work if the mixed window remains incomplete", async () => {
    const { read, calls } = reader([
      { ...page, total_items: 6 },
      { ...last, total_items: 6, truncated: true, next_cursor: "position-2" },
      { items: [item("older"), item("open")], ready_item_ids: ["older"], total_items: 2, truncated: false },
    ]);
    const result = await readWorkGraphLedger(read, 2);
    expect(calls.at(-1)).toEqual({ limit: 2 });
    expect(result.items.map(row => row.id)).toEqual(["done", "failed", "older", "open"]);
    expect(result.more).toBe(true);
    expect(result.liveComplete).toBe(true);
    expect(result.truncated).toBe(true);
    expect(result.readyItemIds).toEqual(["older"]);
  });

  it("never presents a changed or unverifiable page as a complete ledger", async () => {
    for (const invalid of [
      null, { ...last, changed_since_anchor: true }, { ...last, anchor_event_seq: 88 },
      { ...last, event_high_water_mark: 73 }, { ...last, total_items: 4 },
      { ...last, realm_id: "elsewhere" }, { ...last, namespace: "another" },
      { ...last, items: [] }, { ...last, items: [item("done")] },
      { ...last, items: [item("dup"), item("dup")] },
    ]) {
      const { read } = reader([page, invalid]);
      const result = await readWorkGraphWorkingSet(read, 2, 4);
      expect(result.items).toEqual(page.items);
      expect(result.edges).toEqual(page.edges);
      expect(result.truncated).toBe(true);
      expect(result.liveComplete).toBe(false);
      expect(result.more).toBe(false);
      expect(workGraphLedgerNotice(result, 2, 0)).toContain("Refresh");
    }
  });

  it("counts failures outside a partial history only once per ledger version", async () => {
    const pages = [
      { ...page, total_items: 10 },
      { ...last, total_items: 10, truncated: true, next_cursor: "position-2" },
      { items: [item("open")], total_items: 1, truncated: false, event_high_water_mark: 42 },
    ];
    const options = { limit: 2, finished: true, counts: "changed" as const, previous: null };
    const initial = reader([...pages, { total_items: 3, event_high_water_mark: 42 }]);
    const partial = await readWorkGraphPanel(initial.read, options);
    expect(initial.calls.at(-1)).toEqual({ include_terminal: true, statuses: ["failed"], limit: 0 });
    expect(partial.finishedCounts).toEqual({ total: 9, failed: 3 });
    expect(workGraphLedgerNotice(partial.ledger, 3, 2, 2)).toContain("2 failures are outside this page.");
    const second = reader(pages);
    const same = await readWorkGraphPanel(second.read, { ...options, previous: partial.memory });
    expect(second.calls).toHaveLength(3);
    expect(same.finishedCounts).toEqual(partial.finishedCounts);
  });

  it("reads just missing failures on demand and keeps their links without counting overlaps twice", async () => {
    const pages = [
      { ...page, total_items: 10 },
      { ...last, total_items: 10, truncated: true, next_cursor: "position-2" },
      { items: [item("open")], total_items: 1, truncated: false, event_high_water_mark: 42 },
    ];
    const failurePage = {
      total_items: 2, truncated: false, event_high_water_mark: 42,
      items: [item("failed", "failed"), item("older", "failed")],
      edges: [{ from_id: "older", to_id: "failed", kind: "related" }],
    };
    const options = { limit: 2, finished: true, includeFailures: true, counts: "changed" as const, previous: null };
    const door = reader([...pages, failurePage]);
    const partial = await readWorkGraphPanel(door.read, options);
    expect(door.calls.at(-1)).toEqual({ include_terminal: true, statuses: ["failed"], limit: 2 });
    expect(partial.ledger.items.map(item => item.id)).toEqual(["done", "failed", "open", "older"]);
    expect(partial.ledger.edges).toContainEqual(failurePage.edges[0]);
    expect(partial.finishedCounts).toEqual({ total: 9, failed: 2 });
    expect(partial.ledger.truncated).toBe(true);
    expect(partial.ledger.more).toBe(true);

    const small = reader([page, last]);
    const full = await readWorkGraphPanel(small.read, options);
    expect(small.calls).toHaveLength(2);
    expect(full.ledger.truncated).toBe(false);
    const held = reader(pages);
    await readWorkGraphPanel(held.read, { ...options, previous: { ...partial.memory, finishedCounts: { total: 9, failed: 1 } } });
    expect(held.calls).toHaveLength(3);
    for (const mismatch of [{ event_high_water_mark: 43 }, { realm_id: "another" }, { namespace: "other" }, { all_namespaces: true }]) {
      const changed = await readWorkGraphPanel(reader([...pages, { ...failurePage, ...mismatch }]).read, options);
      expect(changed.ledger.items.map(item => item.id)).not.toContain("older");
      expect(changed.ledger.moved).toBe(true);
    }
  });

  it("stops a repeated cursor and propagates a refusal on a continuation", async () => {
    const { read, calls } = reader([page, { ...last, truncated: true, next_cursor: page.next_cursor }]);
    const result = await readWorkGraphWorkingSet(read, 2, 10);
    expect(result.moved).toBe(true);
    expect(result.more).toBe(false);
    expect(calls.length).toBe(2);
    await expect(readWorkGraphLedger(reader([page, new Error("refused")]).read, 2)).rejects.toThrow("refused");
  });
});

describe("history counts from the working snapshot", () => {
  const options = { finished: false, limit: 1, counts: "changed" as const, previous: null };
  const page = {
    operational: true, realm_id: "r", namespace: "team", captured_at: AT,
    event_high_water_mark: 7, anchor_event_seq: 7, changed_since_anchor: false,
    items: [item("a")], total_items: 1, truncated: false, finished_counts: { total: 3, failed: 1 },
  };
  const fallback = { ...page, items: [], finished_counts: undefined };
  it("refreshes the figures even if the working ids never change", async () => {
    const { calls, read } = reader([page, { ...page, event_high_water_mark: 8, anchor_event_seq: 8,
      finished_counts: { total: 4, failed: 2 } }]);
    const first = await readWorkGraphPanel(read, options);
    expect(first.finishedCounts).toEqual(page.finished_counts);
    const second = await readWorkGraphPanel(read, { ...options, previous: first.memory });
    expect(second.finishedCounts).toEqual({ total: 4, failed: 2 });
    expect(second.memory.countedMark).toBe(8);
    expect(calls).toEqual([{ limit: 1 }, { limit: 1 }]);
  });
  it.each(["conflict", "partial", "legacy", "recount failed"])(
    "checks new page counts with unchanged working ids (%s)", async scenario => {
      const warm = { ...page, items: [item("a"), item("b")], total_items: 2, finished_counts: { total: 1, failed: 0 } };
      const next = { ...page, total_items: 2, event_high_water_mark: 8, anchor_event_seq: 8 };
      const counts = { ...next, items: [], finished_counts: undefined };
      const { calls, read } = reader([
        warm,
        { ...next, truncated: true, next_cursor: "second", finished_counts: scenario === "legacy" ? undefined : page.finished_counts },
        { ...next, items: [item("b")], finished_counts: ["legacy", "partial"].includes(scenario)
          ? undefined : { total: 4, failed: 2 } },
        scenario === "recount failed" ? new Error("Unavailable") : { ...counts, total_items: 7 },
        { ...counts, total_items: 2 },
      ]);
      const first = await readWorkGraphPanel(read, { ...options, limit: 2 });
      const result = await readWorkGraphPanel(read, { ...options, previous: first.memory });
      expect(calls.slice(3)).toEqual(scenario === "legacy" ? [] : scenario === "recount failed" ? COUNT_READS.slice(0, 1) : COUNT_READS);
      expect(result.finishedCounts).toEqual(scenario === "legacy" ? warm.finished_counts
        : scenario === "recount failed" ? null : { total: 5, failed: 2 });
    },
  );
  it.each(["consistent", "missing", "inconsistent", "unanchored"])("checks every cursor page (%s)", async scenario => {
    const { calls, read } = reader([
      { ...page, total_items: 2, next_cursor: "next", truncated: true },
      { ...page, items: [item("b")], total_items: 2,
        anchor_event_seq: scenario === "unanchored" ? undefined : 7,
        finished_counts: scenario === "missing" ? undefined : scenario === "inconsistent"
          ? { total: 3, failed: 0 } : page.finished_counts },
      { ...fallback, total_items: 7 }, { ...fallback, total_items: 2 },
    ]);
    const result = await readWorkGraphPanel(read, options);
    const fast = scenario === "consistent";
    expect(result.finishedCounts).toEqual(fast ? page.finished_counts : { total: 5, failed: 2 });
    expect(calls.slice(2)).toEqual(fast ? [] : COUNT_READS);
  });
  it.each([{ total: 2, failed: -1 }, { total: 1, failed: 2 }, { total: 2.5, failed: 0 },
    { total: Number.MAX_SAFE_INTEGER + 1, failed: 0 }])("falls back for invalid counts %j", async counts => {
    const { calls, read } = reader([{ ...page, finished_counts: counts },
      { ...fallback, total_items: 1 }, { ...fallback, total_items: 0 }]);
    expect((await readWorkGraphPanel(read, options)).finishedCounts).toEqual({ total: 0, failed: 0 });
    expect(calls.slice(1)).toEqual(COUNT_READS);
  });
  const history = { ...fallback, items: [item("done", "completed")], total_items: 4,
    next_cursor: "older", truncated: true };
  const historical = { ...options, finished: true, maxPages: 1 };
  it("uses the joined working set's counts when history has advanced", async () => {
    const { calls, read } = reader([{ ...page, event_high_water_mark: 6, anchor_event_seq: 6,
      finished_counts: { total: 3, failed: 0 } }, history, page]);
    const first = await readWorkGraphPanel(read, options);
    const result = await readWorkGraphPanel(read, { ...historical, previous: first.memory });
    expect(result.finishedCounts).toEqual({ total: 3, failed: 1 });
    expect(result.memory.countedMark).toBe(7);
    expect(calls).toHaveLength(3);
  });
  it.each(["legacy", "disagree", "unanchored", "changed"])("counts separately for %s history", async scenario => {
    const { calls, read } = reader([
      { ...history, anchor_event_seq: scenario === "unanchored" ? undefined : 7,
        changed_since_anchor: scenario === "changed" },
      { ...page, finished_counts: scenario === "legacy" ? undefined
        : scenario === "disagree" ? { total: 4, failed: 1 } : page.finished_counts },
      { ...fallback, total_items: 2 },
    ]);
    const result = await readWorkGraphPanel(read, historical);
    expect(result.finishedCounts).toEqual({ total: 3, failed: 2 });
    expect(calls.slice(2)).toEqual([{ include_terminal: true, statuses: ["failed"], limit: 0 }]);
  });
  it("discards live figures across a namespace change", async () => {
    const { read } = reader([history, { ...page, namespace: "another" }]);
    const result = await readWorkGraphPanel(read, historical);
    expect(result.ledger.moved).toBe(true);
    expect(result.finishedCounts).toBeNull();
  });
  it("still fetches the missing failure row on demand and propagates refusals", async () => {
    const { read, calls } = reader([history, page, new Error("refused")]);
    await expect(readWorkGraphPanel(read, { ...historical, includeFailures: true })).rejects.toThrow("refused");
    expect(calls[2]).toEqual({ include_terminal: true, statuses: ["failed"], limit: 1 });
  });
});

describe("read-only History while the cursor is pending", () => {
  const scope = { realm_id: "r", namespace: "team" };
  const page = {
    ...scope, operational: true, captured_at: AT, event_high_water_mark: 7, anchor_event_seq: 7,
    items: [{ ...item("a"), ...scope }, { ...item("b", "completed"), ...scope }],
    total_items: 3, truncated: true, next_cursor: "next",
  };
  const options = {
    previous: { countedScope: scope, countedIds: null, finishedCounts: null },
    limit: 2, finished: true, counts: "changed" as const,
  };
  it("exposes only finished items before the next read, then retires the preview", async () => {
    const order: string[] = [];
    const result = await readWorkGraphPanel(async params => {
      order.push(params.cursor ?? "start");
      return params.cursor ? { ...page, items: [{ ...item("c", "failed"), ...scope }],
        next_cursor: undefined, truncated: false } : page;
    }, { ...options, onHistoryPreview: value => order.push(value ? value.items.map(row => row.id).join(",") : "clear") });
    expect(order).toEqual(["start", "b", "next", "clear"]);
    expect(result.ledger.items.map(row => row.id)).toEqual(["a", "b", "c"]);
  });
  it("withdraws rows on a continuation refusal", async () => {
    const seen: boolean[] = [];
    await expect(readWorkGraphPanel(reader([page, new Error("denied")]).read,
      { ...options, onHistoryPreview: value => seen.push(!!value) })).rejects.toThrow("denied");
    expect(seen).toEqual([true, false]);
  });
  const first = { ...page, total_items: 5 };
  const second = {
    ...first, captured_at: "2026-11-18T09:00:01Z", next_cursor: "older",
    items: [{ ...item("c", "failed"), ...scope }, { ...item("d"), ...scope }],
  };
  it("expands finished rows before reading live work and remembers the full cursor prefix", async () => {
    const live = { ...second, items: [first.items[0], second.items[1]], total_items: 2,
      truncated: false, next_cursor: undefined, finished_counts: { total: 3, failed: 1 } };
    const gateway = reader([first, second, live]);
    const order: string[] = [];
    const result = await readWorkGraphPanel(async params => {
      order.push(params.include_terminal ? params.cursor ?? "start" : "live");
      return gateway.read(params);
    }, { ...options, onHistoryPreview: value => order.push(value ? value.items.map(row => row.id).join(",") : "clear") });
    expect(order.filter(event => event !== "clear")).toEqual(["start", "b", "next", "b,c", "live"]);
    expect(order.at(-1)).toBe("clear");
    expect(result.memory.prefix?.result.items).toEqual([...first.items, ...second.items]);
  });
  it("shows the first finished rows on page two and withdraws them on a live read refusal", async () => {
    const open = { ...first, items: [first.items[0], { ...item("b"), ...scope }] };
    const seen: Array<string | null> = [];
    await expect(readWorkGraphPanel(reader([open, second, new Error("denied")]).read, {
      ...options, onHistoryPreview: value => seen.push(value ? value.items.map(row => row.id).join(",") : null),
    })).rejects.toThrow("denied");
    expect(seen.filter(value => value !== null)).toEqual(["c"]);
    expect(seen.at(-1)).toBeNull();
  });
  it("retires the preview before requesting a replacement window at a time boundary", async () => {
    const gated = { ...first, items: [{ ...first.items[0], not_before: second.captured_at }, first.items[1]] };
    const gateway = reader([gated, second, new Error("stop")]);
    const order: string[] = [];
    await expect(readWorkGraphPanel(async params => {
      order.push(params.cursor ?? "start");
      return gateway.read(params);
    }, { ...options, onHistoryPreview: value => order.push(value ? "show" : "clear") })).rejects.toThrow("stop");
    expect(order).toEqual(["start", "show", "next", "clear", "start"]);
  });
  it("does not project an expanded visit's entire page budget into the preview", async () => {
    const three = { ...second, items: [{ ...item("e", "completed"), ...scope }], next_cursor: "again" };
    const seen: string[] = [];
    const gateway = reader([{ ...first, total_items: 6 }, { ...second, total_items: 6 },
      { ...three, total_items: 6 }, new Error("stop")]);
    await expect(readWorkGraphPanel(gateway.read, {
      ...options, maxPages: 3,
      onHistoryPreview: value => seen.push(value ? value.items.map(row => row.id).join(",") : "clear"),
    })).rejects.toThrow("stop");
    expect(seen).toEqual(["b", "clear"]);
  });
  it.each<[string, WorkGraphSnapshotResult]>([
    ["namespace mismatch", { ...second, namespace: "other" }],
    ["item scope mismatch", { ...second, items: [second.items[0], { ...second.items[1], realm_id: "other" }] }],
    ["duplicate id", { ...second, items: [second.items[0], first.items[0]] }],
    ["moved anchor", { ...second, anchor_event_seq: 8, event_high_water_mark: 8 }],
    ["crossed readiness gate", { ...second, captured_at: "2026-11-18T09:00:02Z" }],
    ["no new finished rows", { ...second, items: [{ ...item("c"), ...scope }, second.items[1]] }],
  ])("does not expand on a second page with %s", async (_, continuation) => {
    const gated = { ...first, items: [{ ...first.items[0], not_before: "2026-11-18T09:00:02Z" }, first.items[1]] };
    const seen: string[] = [];
    await expect(readWorkGraphPanel(reader([gated, continuation, new Error("stop")]).read, {
      ...options, onHistoryPreview: value => { if (value) seen.push(value.items.map(row => row.id).join(",")); },
    })).rejects.toThrow("stop");
    expect(seen).toEqual(["b"]);
  });
  it.each(["namespace", "item", "changed", "duplicate", "anchor", "all", "empty"])(
    "withholds a preview on %s", async reason => {
      const seen: boolean[] = [];
      const changed = { ...page, namespace: reason === "namespace" ? "other" : scope.namespace,
        changed_since_anchor: reason === "changed", all_namespaces: reason === "all",
        anchor_event_seq: reason === "anchor" ? 8 : 7,
        items: reason === "duplicate" ? [page.items[1], page.items[1]]
          : reason === "item" ? [{ ...page.items[1], realm_id: "other" }]
          : reason === "empty" ? [page.items[0]] : page.items };
      await expect(readWorkGraphPanel(reader([changed, new Error("stop")]).read, {
        ...options, onHistoryPreview: value => seen.push(!!value),
      })).rejects.toThrow("stop");
      expect(seen).toEqual([]);
    },
  );
});
