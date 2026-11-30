import { describe, expect, test } from "vitest";

import type { ConversationWorkGraphEntry, ConversationWorkGraphItemRow } from "@console-core";

import { mapFramesToTimelineEntries } from "./adapters";

// A WorkGraph mutation tool answers a receipt of its write, not the item:
// `{"receipt": {id, revision, status, owner?, updated_at, changed, seq}}`.
// The work card moves from that receipt alone.

const AGENT = { agent_id: "planner", member_id: "planner", label: "Planner", kind: "identity" };
const ITEM = "0190f3c2-7d1e-7c55-9d2b-5a1f0c3e9a10";
const TURN = "turn-receipts";
const START_MS = 1_779_405_464_000;
const DUE = "2026-12-24T09:00:00Z";
const OWNER = { kind: "agent", id: "review-worker", display_name: "Review worker" };

interface Call {
  name: string;
  args: Record<string, unknown>;
  result: Record<string, unknown>;
  // Events that carry the result, in order. One by default.
  resultEvents?: string[];
}

function receipt(
  revision: number,
  status: string,
  changed: Record<string, unknown>,
  owner?: Record<string, unknown>,
): Record<string, unknown> {
  return {
    receipt: {
      id: ITEM,
      revision,
      status,
      ...(owner ? { owner } : {}),
      updated_at: `2026-11-30T10:00:0${revision}Z`,
      changed,
      seq: 40 + revision,
    },
  };
}

const CREATE: Call = {
  name: "workgraph_create",
  args: { title: "Review the rollout", priority: "high", due_at: DUE },
  result: receipt(1, "open", { kind: "created", title: "Review the rollout", priority: "high", due_at: DUE }),
};
const CLAIM: Call = {
  name: "workgraph_claim",
  args: { id: ITEM, expected_revision: 1, owner: { key: { kind: "agent", id: "review-worker" } } },
  result: receipt(2, "in_progress", { kind: "claimed", lease_expires_at: "2026-11-30T11:00:02Z" }, OWNER),
};
const UPDATE: Call = {
  name: "workgraph_update",
  args: { id: ITEM, expected_revision: 2, title: "Review the staged rollout", priority: "low" },
  result: receipt(
    3,
    "in_progress",
    { kind: "updated", fields: ["title", "priority"], title: "Review the staged rollout", priority: "low" },
    OWNER,
  ),
};
const ADD_EVIDENCE: Call = {
  name: "workgraph_add_evidence",
  args: { id: ITEM, expected_revision: 3, evidence: { kind: "finding", id: "e1", summary: "what was found" } },
  result: receipt(
    4,
    "in_progress",
    { kind: "evidence_added", evidence_id: "e1", evidence_kind: "finding", evidence_count: 1 },
    OWNER,
  ),
};
const BLOCK: Call = {
  name: "workgraph_block",
  args: { id: ITEM, expected_revision: 4 },
  result: receipt(5, "blocked", { kind: "blocked" }),
};
const CLOSE: Call = {
  name: "workgraph_close",
  args: { id: ITEM, expected_revision: 5, status: "completed" },
  result: receipt(6, "completed", { kind: "closed" }),
};
const WRITES = [CREATE, CLAIM, UPDATE, ADD_EVIDENCE, BLOCK, CLOSE];

// The adapters keep the parsed result of a frame by the frame's id, so every
// set of frames a test builds gets ids of its own.
let frameSets = 0;

function framesOf(calls: Call[]) {
  const set = ++frameSets;
  return calls.flatMap((call, index) => {
    const callId = `wg-receipt-${set}-tc-${index}`;
    const at = START_MS + index * 1_000;
    return [
      {
        id: `${callId}-requested`,
        event: "tool_call_requested",
        interactionId: TURN,
        timestampMs: at,
        data: { id: callId, name: call.name, args: call.args },
      },
      ...(call.resultEvents ?? ["tool_execution_completed"]).map((event, nth) => ({
        id: `${callId}-${event}`,
        event,
        interactionId: TURN,
        timestampMs: at + 200 + nth,
        data: { id: callId, name: call.name, is_error: false, result: JSON.stringify(call.result) },
      })),
    ];
  });
}

function cardAfter(calls: Call[]): ConversationWorkGraphEntry {
  const cards = mapFramesToTimelineEntries(AGENT, framesOf(calls))
    .filter((entry): entry is ConversationWorkGraphEntry => entry.kind === "workgraph");
  expect(cards).toHaveLength(1);
  return cards[0];
}

function rowAfter(calls: Call[]): ConversationWorkGraphItemRow {
  const rows = cardAfter(calls).items.filter((row) => row.itemId === ITEM);
  expect(rows, "the card shows the item the receipts name").toHaveLength(1);
  return rows[0];
}

describe("a work card folds a mutation's receipt", () => {
  test("a create's receipt makes the row: title, priority, due time, status, revision", () => {
    const row = rowAfter(WRITES.slice(0, 1));
    expect(row).toMatchObject({
      itemId: ITEM,
      title: "Review the rollout",
      status: "open",
      priority: "high",
      dueAt: DUE,
      ownerLabel: null,
      revision: 1,
      createdAt: "2026-11-30T10:00:01Z",
      updatedAt: "2026-11-30T10:00:01Z",
    });
  });

  test("a claim's receipt moves the row to in progress under the owner it names", () => {
    const row = rowAfter(WRITES.slice(0, 2));
    expect(row).toMatchObject({
      title: "Review the rollout",
      status: "in_progress",
      priority: "high",
      dueAt: DUE,
      ownerLabel: "Review worker",
      revision: 2,
      createdAt: "2026-11-30T10:00:01Z",
      updatedAt: "2026-11-30T10:00:02Z",
    });
    // An owner the receipt names by key alone is shown by its id.
    const byKey = rowAfter([
      CREATE,
      { ...CLAIM, result: receipt(2, "in_progress", { kind: "claimed" }, { kind: "agent", id: "review-worker" }) },
    ]);
    expect(byKey.ownerLabel).toBe("review-worker");
  });

  test("an update's receipt changes the fields it names and leaves the others", () => {
    const row = rowAfter(WRITES.slice(0, 3));
    expect(row).toMatchObject({
      title: "Review the staged rollout",
      status: "in_progress",
      priority: "low",
      dueAt: DUE,
      ownerLabel: "Review worker",
      revision: 3,
    });
  });

  test("an add_evidence receipt adds the reference it names", () => {
    const row = rowAfter(WRITES.slice(0, 4));
    expect(row.evidence).toEqual(["finding e1"]);
    expect(row).toMatchObject({ title: "Review the staged rollout", status: "in_progress", revision: 4 });
  });

  test("a block's receipt blocks the row and takes its owner away", () => {
    const row = rowAfter(WRITES.slice(0, 5));
    expect(row).toMatchObject({ status: "blocked", blocked: true, ownerLabel: null, revision: 5 });
    expect(row.title).toBe("Review the staged rollout");
    expect(row.evidence).toEqual(["finding e1"]);
    expect(cardAfter(WRITES.slice(0, 5)).status).toBe("blocked");
  });

  test("a close's receipt closes the row and the card", () => {
    const card = cardAfter(WRITES);
    const row = rowAfter(WRITES);
    expect(row).toMatchObject({
      title: "Review the staged rollout",
      status: "completed",
      priority: "low",
      dueAt: DUE,
      ownerLabel: null,
      revision: 6,
    });
    expect(card.status).toBe("completed");
    expect(card.progress).toEqual({ completed: 1, total: 1 });
    expect(card.lastActionFailed).not.toBe(true);
  });

  test("a receipt carried by two events of one call is folded once", () => {
    const twice = { ...ADD_EVIDENCE, resultEvents: ["tool_result_received", "tool_execution_completed"] };
    const row = rowAfter([CREATE, CLAIM, UPDATE, twice]);
    expect(row.evidence).toEqual(["finding e1"]);
    expect(row.revision).toBe(4);
  });

  test("a receipt keeps what a read of the item knew and drops what it says changed", () => {
    const read: Call = {
      name: "workgraph_get",
      args: { id: ITEM },
      result: {
        item: {
          id: ITEM,
          title: "Review the rollout",
          description: "The description a read of the item carried.",
          status: "open",
          priority: "high",
          labels: ["release"],
          revision: 1,
          created_at: "2026-11-30T09:00:00Z",
          updated_at: "2026-11-30T09:00:00Z",
          evidence_refs: [{ kind: "note", id: "n1", summary: "an earlier note" }],
        },
      },
    };
    const described: Call = {
      name: "workgraph_update",
      args: { id: ITEM, expected_revision: 1, description: "A new description." },
      result: receipt(2, "open", { kind: "updated", fields: ["description"] }),
    };
    const row = rowAfter([read, described]);
    expect(row).toMatchObject({
      title: "Review the rollout",
      priority: "high",
      revision: 2,
      createdAt: "2026-11-30T09:00:00Z",
      updatedAt: "2026-11-30T10:00:02Z",
    });
    expect(row.labels).toEqual(["release"]);
    expect(row.evidence).toEqual(["note: an earlier note"]);
    // The receipt says the description changed and does not carry it: the
    // row shows none until the item is read again.
    expect(row.description).toBeNull();
  });

  test("a receipt of an earlier revision never rolls a later read back", () => {
    const later: Call = {
      name: "workgraph_get",
      args: { id: ITEM },
      result: {
        item: {
          id: ITEM,
          title: "Read at a later revision",
          status: "completed",
          priority: "low",
          revision: 9,
          created_at: "2026-11-30T09:00:00Z",
          updated_at: "2026-11-30T12:00:00Z",
        },
      },
    };
    const row = rowAfter([later, CLAIM]);
    expect(row).toMatchObject({
      title: "Read at a later revision",
      status: "completed",
      ownerLabel: null,
      revision: 9,
    });
  });

  test("an answer asked for the whole item folds as the item", () => {
    const whole: Call = {
      name: "workgraph_create",
      args: { title: "Asked for the whole item", answer: "full" },
      result: {
        item: {
          id: ITEM,
          title: "Asked for the whole item",
          description: "The whole item carries its description.",
          status: "open",
          priority: "medium",
          revision: 1,
          created_at: "2026-11-30T09:00:00Z",
          updated_at: "2026-11-30T09:00:00Z",
        },
      },
    };
    const row = rowAfter([whole]);
    expect(row).toMatchObject({
      title: "Asked for the whole item",
      description: "The whole item carries its description.",
      revision: 1,
    });
  });
});

// A WorkGraph list tool answers one short row for each item, as `rows`, not
// the items. The work card folds a row onto the row of its item.

function summaryRow(revision: number, more: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: ITEM,
    title: "Review the rollout",
    status: "open",
    priority: "high",
    revision,
    evidence_count: 0,
    created_at: "2026-11-30T09:00:00Z",
    updated_at: `2026-11-30T10:00:0${revision}Z`,
    ...more,
  };
}

function listed(rows: Array<Record<string, unknown>>): Call {
  return {
    name: "workgraph_list",
    args: {},
    result: { rows, total_items: rows.length, truncated: false },
  };
}

describe("a work card folds a list's summary rows", () => {
  test("a later row moves the short facts of the item's row", () => {
    const row = rowAfter([
      CREATE,
      listed([
        summaryRow(4, {
          title: "Review the staged rollout",
          status: "in_progress",
          priority: "low",
          owner: OWNER,
          due_at: DUE,
          labels: ["notes", "release"],
        }),
      ]),
    ]);
    expect(row).toMatchObject({
      title: "Review the staged rollout",
      status: "in_progress",
      priority: "low",
      ownerLabel: "Review worker",
      dueAt: DUE,
      revision: 4,
      createdAt: "2026-11-30T09:00:00Z",
      updatedAt: "2026-11-30T10:00:04Z",
    });
    expect(row.labels).toEqual(["notes", "release"]);
  });

  test("a row of the revision the item's row already shows only fills what it lacks", () => {
    // The create's receipt left the row at revision 1 without labels.
    const row = rowAfter([
      CREATE,
      listed([summaryRow(1, { title: "Another title for the same revision", labels: ["release"] })]),
    ]);
    expect(row).toMatchObject({ title: "Review the rollout", revision: 1, priority: "high" });
    expect(row.labels).toEqual(["release"]);
  });

  test("a row keeps the description and the evidence a read of the item knew", () => {
    const read: Call = {
      name: "workgraph_get",
      args: { id: ITEM },
      result: {
        item: {
          id: ITEM,
          title: "Review the rollout",
          description: "The description a read of the item carried.",
          status: "open",
          priority: "high",
          labels: ["release", "notes", "a third label"],
          revision: 1,
          created_at: "2026-11-30T09:00:00Z",
          updated_at: "2026-11-30T09:00:00Z",
          evidence_refs: [{ kind: "note", id: "n1", summary: "an earlier note" }],
        },
      },
    };
    const row = rowAfter([
      read,
      // The row says the item has more labels than it carries.
      listed([summaryRow(3, { status: "blocked", labels: ["release"], labels_total: 3, evidence_count: 1 })]),
    ]);
    expect(row).toMatchObject({
      status: "blocked",
      blocked: true,
      revision: 3,
      description: "The description a read of the item carried.",
    });
    expect(row.evidence).toEqual(["note: an earlier note"]);
    expect(row.labels).toEqual(["release", "notes", "a third label"]);
  });

  test("a row of an earlier revision never rolls a later receipt back", () => {
    const row = rowAfter([
      CREATE,
      CLAIM,
      listed([summaryRow(1, { title: "An earlier title", status: "open" })]),
    ]);
    expect(row).toMatchObject({
      title: "Review the rollout",
      status: "in_progress",
      ownerLabel: "Review worker",
      revision: 2,
    });
  });
});
