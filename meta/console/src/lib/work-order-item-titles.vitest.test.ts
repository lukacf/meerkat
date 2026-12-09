/**
 * What a Work orders panel reads for itself of work items: each item once
 * in the session of the page, a few at a time, an answer kept and a read
 * without an answer forgotten.
 *
 * No row reads through a gateway: the read is a function of the row.
 */
import { describe, expect, it } from "vitest";

import {
  ITEM_READS_AT_ONCE,
  createWorkOrderItemTitles,
  workOrderItemWordsIn,
  workOrderItemsWithoutTitle,
  type WorkOrderItemWords,
} from "./work-order-item-titles";

const titled = (title: string, description: string | null = null): WorkOrderItemWords => ({ title, description });

/** A read whose answers the row gives: each call is kept with the
 * functions that answer it. */
function heldRead() {
  const calls: Array<{ itemId: string; answer: (words: WorkOrderItemWords | null) => void; fail: () => void }> = [];
  const read = (itemId: string) => new Promise<WorkOrderItemWords | null>((resolve, reject) => {
    calls.push({ itemId, answer: resolve, fail: () => reject(new Error("no answer")) });
  });
  return { calls, read };
}

/** Let the promise callbacks that are due run. */
const settled = async () => {
  for (let turn = 0; turn < 5; turn += 1) await Promise.resolve();
};

describe("what a Work orders panel reads for itself of work items", () => {
  it("reads an item once, keeps its title and its description and tells its listeners", async () => {
    const titles = createWorkOrderItemTitles();
    const { calls, read } = heldRead();
    let told = 0;
    const end = titles.subscribe(() => { told += 1; });
    const before = titles.version();

    titles.read(["item-1"], read);
    titles.read(["item-1"], read);
    expect(calls.map((call) => call.itemId)).toEqual(["item-1"]);
    expect(titles.titleOf("item-1")).toBeUndefined();
    expect(titles.descriptionOf("item-1")).toBeUndefined();

    calls[0].answer({ title: "  Count the vault  ", description: " Before the audit. " });
    await settled();
    expect(titles.titleOf("item-1")).toBe("Count the vault");
    expect(titles.descriptionOf("item-1")).toBe("Before the audit.");
    expect(told).toBe(1);
    expect(titles.version()).not.toBe(before);

    // An answer that is kept is asked for no more, by this read or another.
    titles.read(["item-1"], heldRead().read);
    titles.read(["item-1"], read);
    expect(calls).toHaveLength(1);

    end();
    titles.read(["item-2"], read);
    calls[1].answer(titled("Another"));
    await settled();
    expect(told).toBe(1);
    // An item without a description has none, and is known to have none.
    expect([titles.titleOf("item-2"), titles.descriptionOf("item-2")]).toEqual(["Another", null]);
  });

  it("forgets everything when it is cleared: a kept answer is gone and is asked for again, and an answer to a read made before the clearing is not kept", async () => {
    const titles = createWorkOrderItemTitles();
    const { calls, read } = heldRead();
    let told = 0;
    titles.subscribe(() => { told += 1; });
    titles.read(["kept", "under-way"], read);
    calls[0].answer(titled("Count the vault", "Before the audit."));
    await settled();
    expect(titles.titleOf("kept")).toBe("Count the vault");
    expect(told).toBe(1);

    const before = titles.version();
    titles.clear();
    // What was kept is gone, and the listeners are told.
    expect([titles.titleOf("kept"), titles.descriptionOf("kept")]).toEqual([undefined, undefined]);
    expect(titles.version()).not.toBe(before);
    expect(told).toBe(2);

    // The read that was under way answers after the clearing: its answer is of before, and is not kept.
    calls[1].answer(titled("Ship the fix"));
    await settled();
    expect(titles.titleOf("under-way")).toBeUndefined();

    // Both are asked for again by the next read, each once.
    titles.read(["kept", "under-way"], read);
    expect(calls.map((call) => call.itemId)).toEqual(["kept", "under-way", "kept", "under-way"]);
    calls[2].answer(titled("Count the vault"));
    calls[3].answer(titled("Ship the fix"));
    await settled();
    expect([titles.titleOf("kept"), titles.titleOf("under-way")]).toEqual(["Count the vault", "Ship the fix"]);
    // A cleared store reads no more at once than before.
    titles.clear();
    titles.read(Array.from({ length: ITEM_READS_AT_ONCE + 2 }, (_, index) => `more-${index}`), read);
    expect(calls).toHaveLength(4 + ITEM_READS_AT_ONCE);
  });

  it("forgets what it holds when the caller is an operator no more, where it was told that the caller was one, and only once", async () => {
    const titles = createWorkOrderItemTitles();
    const { calls, read } = heldRead();
    let told = 0;
    titles.subscribe(() => { told += 1; });
    titles.read(["item-1"], read);
    calls[0].answer(titled("Count the vault"));
    await settled();
    const before = titles.clearings();
    // Never told that the caller was an operator: nothing is dropped, and nobody is told anything.
    expect(titles.dropOperator()).toBe(false);
    expect(titles.titleOf("item-1")).toBe("Count the vault");
    expect(titles.clearings()).toBe(before);
    expect(told).toBe(1);
    // Told so: everything it holds is dropped, the clearing is counted, and the listeners are told.
    titles.markOperator();
    expect(titles.titleOf("item-1")).toBe("Count the vault");
    expect(titles.dropOperator()).toBe(true);
    expect(titles.titleOf("item-1")).toBeUndefined();
    expect(titles.clearings()).toBe(before + 1);
    expect(told).toBe(2);
    // The mark went with what was dropped: a second time drops nothing, and counts nothing.
    expect(titles.dropOperator()).toBe(false);
    expect(titles.clearings()).toBe(before + 1);
    // A read that ends does not count as a clearing.
    titles.read(["item-1"], read);
    calls[1].answer(titled("Count the vault"));
    await settled();
    expect(titles.clearings()).toBe(before + 1);
    // A clearing takes the mark away too.
    titles.markOperator();
    titles.clear();
    expect(titles.clearings()).toBe(before + 2);
    expect(titles.dropOperator()).toBe(false);
  });

  it("keeps that the gateway gave no item or no words, and does not ask again", async () => {
    const titles = createWorkOrderItemTitles();
    const { calls, read } = heldRead();
    titles.read(["refused", "untitled"], read);
    calls[0].answer(null);
    calls[1].answer({ title: "   ", description: "" });
    await settled();
    expect([titles.titleOf("refused"), titles.descriptionOf("refused")]).toEqual([null, null]);
    expect([titles.titleOf("untitled"), titles.descriptionOf("untitled")]).toEqual([null, null]);
    titles.read(["refused", "untitled"], read);
    expect(calls).toHaveLength(2);
  });

  it("forgets a read that got no answer, so that the item is asked for again", async () => {
    const titles = createWorkOrderItemTitles();
    const { calls, read } = heldRead();
    titles.read(["item-1"], read);
    calls[0].fail();
    await settled();
    expect(titles.titleOf("item-1")).toBeUndefined();

    titles.read(["item-1"], read);
    expect(calls).toHaveLength(2);
    calls[1].answer(titled("Count the vault"));
    await settled();
    expect(titles.titleOf("item-1")).toBe("Count the vault");
  });

  it("forgets a read that threw before it asked", async () => {
    const titles = createWorkOrderItemTitles();
    titles.read(["item-1"], () => { throw new Error("not sent"); });
    await settled();
    expect(titles.titleOf("item-1")).toBeUndefined();
    const { calls, read } = heldRead();
    titles.read(["item-1"], read);
    expect(calls).toHaveLength(1);
  });

  it("reads a few items at a time, and the next as one ends", async () => {
    const titles = createWorkOrderItemTitles();
    const { calls, read } = heldRead();
    const ids = Array.from({ length: ITEM_READS_AT_ONCE + 3 }, (_, index) => `item-${index}`);
    titles.read(ids, read);
    expect(calls).toHaveLength(ITEM_READS_AT_ONCE);

    calls[0].answer(titled("First"));
    await settled();
    expect(calls).toHaveLength(ITEM_READS_AT_ONCE + 1);
    calls[1].fail();
    await settled();
    expect(calls).toHaveLength(ITEM_READS_AT_ONCE + 2);

    for (const call of calls.slice(2)) call.answer(titled(`Title of ${call.itemId}`));
    await settled();
    // The last one waited until a read ended.
    expect(calls).toHaveLength(ids.length);
    calls[ids.length - 1].answer(titled("Last"));
    await settled();
    expect(ids.map((id) => titles.titleOf(id))).toEqual([
      "First",
      undefined,
      ...ids.slice(2, -1).map((id) => `Title of ${id}`),
      "Last",
    ]);
    // Each item was asked for once.
    expect(calls.map((call) => call.itemId)).toEqual(ids);
  });

  it("asks for no item without an id", () => {
    const titles = createWorkOrderItemTitles();
    const { calls, read } = heldRead();
    titles.read(["", "item-1", "item-1"], read);
    expect(calls.map((call) => call.itemId)).toEqual(["item-1"]);
  });
});

describe("the words in the answer to the read of one work item", () => {
  it("are the item's title and description, trimmed", () => {
    expect(workOrderItemWordsIn({ item: { id: "item-1", title: " Count the vault ", description: " Before the audit. ", status: "completed" } }))
      .toEqual({ title: "Count the vault", description: "Before the audit." });
    expect(workOrderItemWordsIn({ item: { title: "Count the vault" } })).toEqual({ title: "Count the vault", description: null });
  });

  it("are none where the answer holds none", () => {
    for (const answer of [null, undefined, "text", 7, {}, { item: null }, { item: {} }, { item: { title: "", description: "  " } }, { item: { title: 7, description: {} } }, { title: "not an item" }]) {
      expect(workOrderItemWordsIn(answer)).toEqual({ title: null, description: null });
    }
  });
});

describe("the items of orders that have no title", () => {
  const item = (itemId: string) => ({ subject: { kind: "item", itemId } });
  const proposed = { subject: { kind: "proposed", title: "New work" } };

  it("are the items the console has no title for, each once, in the order of the orders", () => {
    const held = (itemId: string) => (itemId === "held" ? "A held item" : undefined);
    expect(workOrderItemsWithoutTitle([item("b"), proposed, item("held"), item("a"), item("b")], held)).toEqual(["b", "a"]);
  });

  it("are none where every order is about new work or a titled item", () => {
    expect(workOrderItemsWithoutTitle([proposed, item("held")], () => "A held item")).toEqual([]);
    expect(workOrderItemsWithoutTitle([], () => undefined)).toEqual([]);
  });
});
