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

  test("an unblock receipt returns the same row to open without claiming it", () => {
    const row = rowAfter([...WRITES.slice(0, 5), write("workgraph_unblock", 6, "open", { kind: "unblocked" })]);
    expect(row).toMatchObject({ status: "open", blocked: false, ownerLabel: null, revision: 6 });
    expect(row.evidence).toEqual(["finding e1"]);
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
    expect(row.detailOwed).toBeUndefined();
  });
});

// A receipt names what its own write changed. The card keeps the text a read
// of the item left (description, labels, evidence lines) only across a step
// it followed: a receipt exactly one revision past the row. Past revisions it
// did not follow, somebody else wrote, and the text may be another: the row
// drops it and owes a read of the whole item.

function readAt(revision: number, more: Record<string, unknown> = {}): Call {
  return {
    name: "workgraph_get",
    args: { id: ITEM },
    result: {
      item: {
        id: ITEM,
        title: "Review the rollout",
        description: "The description a read of the item carried.",
        status: "open",
        priority: "high",
        due_at: DUE,
        labels: ["release", "notes"],
        revision,
        created_at: "2026-11-30T09:00:00Z",
        updated_at: "2026-11-30T09:00:00Z",
        evidence_refs: [{ kind: "note", id: "n1", summary: "an earlier note" }],
        ...more,
      },
    },
  };
}

function write(name: string, revision: number, status: string, changed: Record<string, unknown>, owner?: Record<string, unknown>): Call {
  return { name, args: { id: ITEM, expected_revision: revision - 1 }, result: receipt(revision, status, changed, owner) };
}

describe("a work card shows no text it cannot vouch for", () => {
  test("a receipt one revision past a read keeps the read's text, and the row owes no read", () => {
    const row = rowAfter([readAt(1), write("workgraph_claim", 2, "in_progress", { kind: "claimed" }, OWNER)]);
    expect(row).toMatchObject({
      status: "in_progress",
      ownerLabel: "Review worker",
      revision: 2,
      priority: "high",
      dueAt: DUE,
      description: "The description a read of the item carried.",
    });
    expect(row.labels).toEqual(["release", "notes"]);
    expect(row.evidence).toEqual(["note: an earlier note"]);
    expect(row.detailOwed).toBeUndefined();
  });

  test("a receipt past revisions the card did not follow drops the text and owes a whole read", () => {
    const row = rowAfter([readAt(1), write("workgraph_claim", 5, "in_progress", { kind: "claimed" }, OWNER)]);
    expect(row).toMatchObject({
      title: "Review the rollout",
      status: "in_progress",
      ownerLabel: "Review worker",
      revision: 5,
      description: null,
      // The priority and the due time are the row's at revision 1, and the
      // receipt names neither: they are not shown as revision 5's.
      priority: null,
      dueAt: null,
      detailOwed: true,
    });
    expect(row.labels).toBeUndefined();
    expect(row.evidence).toBeUndefined();
  });

  test("a read of the whole item settles a row that owed one", () => {
    const row = rowAfter([
      readAt(1),
      write("workgraph_claim", 5, "in_progress", { kind: "claimed" }, OWNER),
      readAt(5, { description: "The description at revision five.", status: "in_progress", labels: ["later"] }),
    ]);
    expect(row).toMatchObject({ revision: 5, description: "The description at revision five.", priority: "high", dueAt: DUE });
    expect(row.labels).toEqual(["later"]);
    expect(row.evidence).toEqual(["note: an earlier note"]);
    expect(row.detailOwed).toBeUndefined();
  });

  test("a receipt for an item the card never read makes a row by its id that owes a whole read", () => {
    const row = rowAfter([CLAIM]);
    expect(row).toMatchObject({
      itemId: ITEM,
      title: ITEM,
      status: "in_progress",
      ownerLabel: "Review worker",
      revision: 2,
      detailOwed: true,
    });
  });

  test("a create's receipt owes a read of the description and the labels it does not carry", () => {
    expect(rowAfter([CREATE]).detailOwed).toBe(true);
    // Receipts that follow one another keep the short facts and still owe it.
    const row = rowAfter(WRITES);
    expect(row).toMatchObject({ title: "Review the staged rollout", priority: "low", dueAt: DUE, revision: 6, detailOwed: true });
  });

  test("an update that names the labels drops the labels a read knew and owes the read", () => {
    const row = rowAfter([readAt(1), write("workgraph_update", 2, "open", { kind: "updated", fields: ["labels"] })]);
    expect(row.labels).toBeUndefined();
    expect(row.description).toBe("The description a read of the item carried.");
    expect(row.evidence).toEqual(["note: an earlier note"]);
    expect(row.detailOwed).toBe(true);
  });

  test("an update that clears the due time clears it on the row", () => {
    const row = rowAfter([readAt(1), write("workgraph_update", 2, "open", { kind: "updated", fields: ["due_at"] })]);
    expect(row.dueAt).toBeNull();
    expect(row.detailOwed).toBeUndefined();
  });

  test("a release's receipt takes the owner away and keeps the rest", () => {
    const row = rowAfter([
      readAt(1),
      write("workgraph_claim", 2, "in_progress", { kind: "claimed" }, OWNER),
      write("workgraph_release", 3, "open", { kind: "released" }),
    ]);
    expect(row).toMatchObject({ status: "open", ownerLabel: null, revision: 3, priority: "high", dueAt: DUE });
    expect(row.description).toBe("The description a read of the item carried.");
    expect(row.detailOwed).toBeUndefined();
  });

  test("an evidence receipt whose count is not the lines held and its own drops the lines", () => {
    const added = (count: number) => write(
      "workgraph_add_evidence",
      2,
      "open",
      { kind: "evidence_added", evidence_id: "e2", evidence_kind: "finding", evidence_count: count },
    );
    const followed = rowAfter([readAt(1), added(2)]);
    expect(followed.evidence).toEqual(["note: an earlier note", "finding e2"]);
    expect(followed.detailOwed).toBeUndefined();
    // The item holds five references and the row knows two of them.
    const short = rowAfter([readAt(1), added(5)]);
    expect(short.evidence).toBeUndefined();
    expect(short.detailOwed).toBe(true);
  });

  test("a written title of the length a receipt cuts at may be a head: the row owes the whole read", () => {
    const head = "t".repeat(120);
    const row = rowAfter([
      readAt(1),
      write("workgraph_update", 2, "open", { kind: "updated", fields: ["title"], title: head }),
    ]);
    expect(row.title).toBe(head);
    expect(row.detailOwed).toBe(true);
    const short = rowAfter([
      readAt(1),
      write("workgraph_update", 2, "open", { kind: "updated", fields: ["title"], title: "A short title" }),
    ]);
    expect(short.detailOwed).toBeUndefined();
  });

  test("a receipt without a ledger position folds as one with it", () => {
    const withSeq = rowAfter([CREATE, CLAIM]);
    const strip = (call: Call): Call => {
      const { seq: _seq, ...rest } = call.result.receipt as Record<string, unknown>;
      return { ...call, result: { receipt: rest } };
    };
    const withoutSeq = rowAfter([strip(CREATE), strip(CLAIM)]);
    expect(withoutSeq).toEqual(withSeq);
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

  test("a row past the revision a read left drops the description and the cut labels, and owes a whole read", () => {
    const read = readAt(1, { labels: ["release", "notes", "a third label"] });
    const row = rowAfter([
      read,
      // The row says the item has more labels than it carries, and as many
      // references as the read knew.
      listed([summaryRow(3, { status: "blocked", labels: ["release"], labels_total: 3, evidence_count: 1 })]),
    ]);
    expect(row).toMatchObject({
      status: "blocked",
      blocked: true,
      revision: 3,
      // Somebody wrote twice since the read: its description is not shown as
      // revision 3's, and neither is its label list, of which the row carries
      // only a part.
      description: null,
      detailOwed: true,
    });
    expect(row.labels).toBeUndefined();
    // References are only ever added: as many as the read knew are the same.
    expect(row.evidence).toEqual(["note: an earlier note"]);
  });

  test("a row whose evidence count is not the lines the card holds drops the lines", () => {
    const row = rowAfter([readAt(1), listed([summaryRow(3, { evidence_count: 2 })])]);
    expect(row.evidence).toBeUndefined();
    expect(row.detailOwed).toBe(true);
  });

  test("a later row that carries its labels whole shows them", () => {
    const row = rowAfter([readAt(1), listed([summaryRow(3, { labels: ["later"], evidence_count: 1 })])]);
    expect(row.labels).toEqual(["later"]);
    expect(row.description).toBeNull();
    expect(row.detailOwed).toBe(true);
  });

  test("a row of the revision a receipt left fills a title that is only the id and a missing due time", () => {
    // The card never read the item: the claim's receipt left a row by its id.
    const row = rowAfter([
      CLAIM,
      listed([summaryRow(2, { status: "in_progress", owner: OWNER, due_at: DUE })]),
    ]);
    expect(row).toMatchObject({
      title: "Review the rollout",
      dueAt: DUE,
      priority: "high",
      status: "in_progress",
      ownerLabel: "Review worker",
      revision: 2,
      detailOwed: true,
    });
  });

  test("a row without an owner and without labels shows neither", () => {
    const row = rowAfter([CREATE, CLAIM, listed([summaryRow(5)])]);
    expect(row).toMatchObject({ status: "open", ownerLabel: null, revision: 5, dueAt: null });
    expect(row.labels).toBeUndefined();
  });

  test("cut labels never stand in for a list the card does not hold", () => {
    const row = rowAfter([CREATE, listed([summaryRow(1, { labels: ["release"], labels_total: 9 })])]);
    expect(row.labels).toBeUndefined();
    expect(row.detailOwed).toBe(true);
  });

  test("a row alone makes a row that owes the whole read", () => {
    const row = rowAfter([listed([summaryRow(2, { labels: ["release"] })])]);
    expect(row).toMatchObject({ title: "Review the rollout", revision: 2, description: null, detailOwed: true });
    expect(row.labels).toEqual(["release"]);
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

// An item can carry a finish-by target. A receipt names it when the write
// changed it, and a summary row names the target the item holds.

const FINISH = "2027-01-15T17:00:00Z";
const LATER_FINISH = "2027-02-01T17:00:00Z";

describe("a work card follows the finish-by target through receipts and rows", () => {
  test("a create's receipt that names a target sets it on the row", () => {
    const row = rowAfter([
      write("workgraph_create", 1, "open", { kind: "created", title: "Review the rollout", priority: "high", finish_by: FINISH }),
    ]);
    expect(row.finishBy).toBe(FINISH);
  });

  test("a create's receipt without a target leaves the row without one", () => {
    expect(rowAfter([CREATE]).finishBy).toBeNull();
  });

  test("an update's receipt that sets the target moves it on the row and owes no read", () => {
    const row = rowAfter([
      readAt(1, { finish_by: FINISH }),
      write("workgraph_update", 2, "open", { kind: "updated", fields: ["finish_by"], finish_by: LATER_FINISH }),
    ]);
    expect(row.finishBy).toBe(LATER_FINISH);
    expect(row.description).toBe("The description a read of the item carried.");
    expect(row.detailOwed).toBeUndefined();
  });

  test("an update's receipt that names the target and carries none clears it on the row", () => {
    const row = rowAfter([
      readAt(1, { finish_by: FINISH }),
      write("workgraph_update", 2, "open", { kind: "updated", fields: ["finish_by"] }),
    ]);
    expect(row.finishBy).toBeNull();
    expect(row.detailOwed).toBeUndefined();
  });

  test("a receipt one revision past a read keeps the read's target", () => {
    const row = rowAfter([
      readAt(1, { finish_by: FINISH }),
      write("workgraph_claim", 2, "in_progress", { kind: "claimed" }, OWNER),
    ]);
    expect(row.finishBy).toBe(FINISH);
  });

  test("a receipt past revisions the card did not follow drops the target", () => {
    const row = rowAfter([
      readAt(1, { finish_by: FINISH }),
      write("workgraph_claim", 5, "in_progress", { kind: "claimed" }, OWNER),
    ]);
    // The target is the row's at revision 1 and the receipt does not name
    // it: it is not shown as revision 5's.
    expect(row.finishBy).toBeNull();
    expect(row.detailOwed).toBe(true);
  });

  test("a later summary row names the target the item holds", () => {
    const row = rowAfter([CREATE, listed([summaryRow(4, { finish_by: FINISH })])]);
    expect(row).toMatchObject({ revision: 4, finishBy: FINISH });
  });

  test("a later summary row without a target takes the row's target away", () => {
    const row = rowAfter([readAt(1, { finish_by: FINISH }), listed([summaryRow(3, { evidence_count: 1 })])]);
    expect(row).toMatchObject({ revision: 3, finishBy: null });
  });

  test("a row of the revision a receipt left fills a target the row lacks", () => {
    // The card never read the item: the claim's receipt left a row by its id.
    const row = rowAfter([CLAIM, listed([summaryRow(2, { status: "in_progress", owner: OWNER, finish_by: FINISH })])]);
    expect(row).toMatchObject({ revision: 2, finishBy: FINISH });
  });
});

// A later release may say more in a receipt than this card knows. Which is
// which:
// - Another member of `changed` or another name in `fields`, beside a kind
//   of change the card knows: read past. The card knows what that kind
//   changes, so the row keeps what a read left and owes nothing.
// - Another kind of change, or none named: the card cannot know what the
//   write changed, so its copy of the item may no longer be true. The row
//   moves to the receipt's status, owner and revision, drops what the
//   receipt does not carry and owes a read of the whole item.

describe("a work card and a receipt that says more than it knows", () => {
  test("a member of `changed` and a field name the card does not know change nothing it shows", () => {
    const row = rowAfter([
      readAt(1, { finish_by: FINISH }),
      write("workgraph_update", 2, "open", {
        kind: "updated",
        fields: ["priority", "a_later_field"],
        priority: "low",
        a_later_field: { any: ["shape", 1] },
        a_later_member: "said beside the fields",
      }),
    ]);
    expect(row).toMatchObject({
      title: "Review the rollout",
      status: "open",
      priority: "low",
      dueAt: DUE,
      finishBy: FINISH,
      description: "The description a read of the item carried.",
      revision: 2,
    });
    expect(row.detailOwed).toBeUndefined();
  });

  test("a kind of change the card does not know moves the short facts, drops what the receipt does not carry and owes a whole read", () => {
    const row = rowAfter([
      readAt(1, { finish_by: FINISH }),
      write("workgraph_update", 2, "in_progress", { kind: "a_later_kind", a_later_member: 7 }, OWNER),
    ]);
    expect(row).toMatchObject({
      title: "Review the rollout",
      status: "in_progress",
      ownerLabel: "Review worker",
      revision: 2,
      // The card cannot know what such a write changed: the text, the
      // priority, the due time and the target a read left are not shown as
      // this revision's.
      description: null,
      priority: null,
      dueAt: null,
      finishBy: null,
      detailOwed: true,
    });
    expect(row.labels).toBeUndefined();
    expect(row.evidence).toBeUndefined();
  });

  test("a receipt that names no kind of change is folded the same way", () => {
    const row = rowAfter([readAt(1, { finish_by: FINISH }), write("workgraph_update", 2, "open", {})]);
    expect(row).toMatchObject({
      title: "Review the rollout",
      status: "open",
      revision: 2,
      description: null,
      finishBy: null,
      detailOwed: true,
    });
  });
});

// A write asked for the whole item answers the item as the write left it.
// Its targets are read after the write; where that read failed the answer
// carries the item without them and says so beside it:
// `{"item": {...}, "targets_not_read": {"cause": "read_failed_after_write"}}`.
// The item then names no target, and that is not "the item has none".

function wholeAnswer(revision: number, more: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    id: ITEM,
    title: "Review the rollout",
    description: "The description a read of the item carried.",
    status: "in_progress",
    priority: "high",
    due_at: DUE,
    labels: ["release", "notes"],
    revision,
    created_at: "2026-11-30T09:00:00Z",
    updated_at: `2026-11-30T10:00:0${revision}Z`,
    ...more,
  };
}

describe("a work card and a whole answer whose targets could not be read", () => {
  test("an item answered with targets_not_read shows no target and owes a whole read", () => {
    const row = rowAfter([
      readAt(1, { finish_by: FINISH }),
      {
        name: "workgraph_claim",
        args: { id: ITEM, expected_revision: 1, answer: "full" },
        result: {
          item: wholeAnswer(2),
          targets_not_read: { cause: "read_failed_after_write" },
        },
      },
    ]);
    expect(row).toMatchObject({
      status: "in_progress",
      revision: 2,
      description: "The description a read of the item carried.",
      // The answer could not read the target: the card does not show the
      // one it held as this revision's, nor "none" as a fact.
      finishBy: null,
      detailOwed: true,
    });
  });

  test("the same answer with its targets read shows the target and owes nothing", () => {
    const row = rowAfter([
      readAt(1, { finish_by: FINISH }),
      {
        name: "workgraph_claim",
        args: { id: ITEM, expected_revision: 1, answer: "full" },
        result: { item: wholeAnswer(2, { finish_by: LATER_FINISH }) },
      },
    ]);
    expect(row).toMatchObject({ status: "in_progress", revision: 2, finishBy: LATER_FINISH });
    expect(row.detailOwed).toBeUndefined();
  });

  test("a read of the whole item settles a row whose targets were not read", () => {
    const row = rowAfter([
      {
        name: "workgraph_claim",
        args: { id: ITEM, expected_revision: 1, answer: "full" },
        result: {
          item: wholeAnswer(2),
          targets_not_read: { cause: "read_failed_after_write" },
        },
      },
      {
        name: "workgraph_get",
        args: { id: ITEM },
        result: { item: wholeAnswer(2, { finish_by: FINISH }) },
      },
    ]);
    expect(row).toMatchObject({ revision: 2, finishBy: FINISH });
    expect(row.detailOwed).toBeUndefined();
  });
});
