import { test } from "node:test";
import assert from "node:assert/strict";
import {
  parseWorkGraphGoalResult,
  parseWorkGraphItem,
  parseWorkGraphTargetsNotRead,
  parseWrittenWorkGraphItem,
} from "../src/types.js";
import type { WorkGraphGoalResult, WorkGraphItem, WorkGraphTargetsNotRead } from "../src/index.js";

const notRead = { cause: "read_failed_after_write" };
const finishBy = "2030-01-02T03:04:05Z";

test("an item write carries targetsNotRead when its answer has it", () => {
  const written: WorkGraphItem = parseWrittenWorkGraphItem({
    item: { id: "work_test", revision: 2 },
    targets_not_read: notRead,
  });
  const carried: WorkGraphTargetsNotRead | undefined = written.targetsNotRead;
  assert.deepEqual(carried, { cause: "read_failed_after_write" });
  // Not read: this does not say the item has no target.
  assert.equal(written.finishBy, null);
  assert.equal(written.revision, 2);
});

test("an item write whose targets were read carries none", () => {
  const written = parseWrittenWorkGraphItem({
    item: { id: "work_test", revision: 2, finish_by: finishBy },
  });
  assert.equal(written.targetsNotRead, undefined);
  assert.equal("targetsNotRead" in written, false);
  assert.equal(written.finishBy, finishBy);
  // An item that is read never carries it.
  assert.equal("targetsNotRead" in parseWorkGraphItem({ id: "work_test" }), false);
});

test("a goal write carries targetsNotRead beside its item and binding", () => {
  const result: WorkGraphGoalResult = parseWorkGraphGoalResult({
    item: { id: "work_goal", revision: 4 },
    attention: { binding_id: "binding_1" },
    targets_not_read: notRead,
  });
  assert.deepEqual(result.targetsNotRead, { cause: "read_failed_after_write" });
  assert.equal(result.item.id, "work_goal");
  assert.equal(result.item.finishBy, null);
  assert.equal(result.attention.bindingId, "binding_1");

  const read = parseWorkGraphGoalResult({
    item: { id: "work_goal", revision: 4, finish_by: finishBy },
    attention: { binding_id: "binding_1" },
  });
  assert.equal("targetsNotRead" in read, false);
  assert.equal(read.item.finishBy, finishBy);
});

test("a cause the SDK does not know is read past, and a member that is no object is none", () => {
  assert.deepEqual(parseWorkGraphTargetsNotRead({ targets_not_read: { cause: "a_later_cause" } }), {
    cause: "a_later_cause",
  });
  assert.deepEqual(parseWorkGraphTargetsNotRead({ targets_not_read: {} }), { cause: "" });
  assert.equal(parseWorkGraphTargetsNotRead({ targets_not_read: null }), undefined);
  assert.equal(parseWorkGraphTargetsNotRead({ targets_not_read: "yes" }), undefined);
  assert.equal(parseWorkGraphTargetsNotRead({}), undefined);
});
