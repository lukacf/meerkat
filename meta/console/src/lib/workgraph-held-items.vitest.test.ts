import { describe, expect, it } from "vitest";

import { agentWorkItems } from "../ConsoleApp";
import type { WorkGraphSnapshotResult, WorkGraphWireItem } from "../types";
import { workOrderHeldItems, workOrderItemTitles } from "./work-orders-door";
import { readWorkGraphLedger, readWorkGraphPanel } from "./workgraph-read";

// Two other parts of the Console read the work items the app holds: Agent
// details (an agent's open work) and the Work orders panel (the items a
// person holds and may hand over). Both want unfinished items. The app's
// default read is now the working set, so both get every unfinished item,
// where a page of every status could leave out the ones updated longest ago.

const AT = "2026-11-18T09:00:00Z";
const PERSON = "operator@example.test";
const FINISHED = new Set(["completed", "cancelled", "failed"]);

/// A history of `finished` completed items, updated most recently, and behind
/// them two items in progress: one an agent claimed, one a person claimed.
function ledgerOf(finished: number): WorkGraphWireItem[] {
  return [
    ...Array.from({ length: finished }, (_, index): WorkGraphWireItem => ({
      id: `done-${index}`, title: `Finished ${index}`, status: "completed", revision: 2, created_at: AT, updated_at: AT,
    })),
    {
      id: "agents-item", title: "Reconcile the ledger", status: "in_progress", revision: 3, created_at: AT, updated_at: AT,
      claim: { owner: { key: { kind: "agent", id: "planner" } }, claimed_at: AT },
    },
    {
      id: "persons-item", title: "Sign off the release", status: "in_progress", revision: 5, created_at: AT, updated_at: AT,
      claim: { owner: { key: { kind: "principal", id: PERSON } }, claimed_at: AT },
    },
  ];
}

/// The runtime's snapshot over `ledger`: the working set unless finished
/// rows are asked for, a status filter, cut at the limit.
function door(ledger: WorkGraphWireItem[]) {
  return async (params: { include_terminal?: boolean; limit: number; statuses?: string[] }): Promise<WorkGraphSnapshotResult> => {
    const matching = ledger.filter((entry) => (
      (params.include_terminal === true || !FINISHED.has(entry.status || "open"))
      && (!params.statuses || params.statuses.includes(entry.status || "open"))
    ));
    const page = matching.slice(0, params.limit);
    return { captured_at: AT, items: page, edges: [], attention: [], ready_item_ids: [], total_items: matching.length, truncated: page.length < matching.length };
  };
}

const defaultRead = async (ledger: WorkGraphWireItem[]) =>
  (await readWorkGraphPanel(door(ledger), { limit: 1000, finished: false, counts: "changed", previous: null })).ledger.items;

describe("the other readers of the work items the app holds", () => {
  it("Agent details lists an agent's open work from the default read, however long the history", async () => {
    const ledger = ledgerOf(1000);
    // One page of every status holds the 1,000 finished items and neither claim.
    const page = await door(ledger)({ include_terminal: true, limit: 1000 });
    expect(agentWorkItems(page.items, "planner", undefined)).toEqual([]);
    // The default read holds the working set.
    const work = agentWorkItems(await defaultRead(ledger), "planner", undefined);
    expect(work.map((entry) => [entry.id, entry.title, entry.status])).toEqual([["agents-item", "Reconcile the ledger", "in_progress"]]);
  });

  it("the Work orders panel is offered the items a person holds from the default read", async () => {
    const ledger = ledgerOf(1000);
    const page = await door(ledger)({ include_terminal: true, limit: 1000 });
    expect(workOrderHeldItems(page.items, PERSON)).toEqual([]);
    const held = workOrderHeldItems(await defaultRead(ledger), PERSON);
    expect(held.map((entry) => [entry.id, entry.title, entry.revision])).toEqual([["persons-item", "Sign off the release", 5]]);
  });

  it("titles an order's unfinished item from the default read, and a finished one only once finished items are read", async () => {
    const ledger = ledgerOf(3);
    const titles = workOrderItemTitles(await defaultRead(ledger));
    expect(titles("persons-item")).toBe("Sign off the release");
    // The default read holds no finished row: such an item is named by its id.
    expect(titles("done-0")).toBeUndefined();
    const withFinished = workOrderItemTitles((await readWorkGraphLedger(door(ledger), 1000)).items);
    expect(withFinished("done-0")).toBe("Finished 0");
  });
});
