/**
 * The choice of a stored occurrence and the judgment of the ones before it
 * (`stored-occurrence.ts`), over snapshots made up here. No gateway: these
 * rows hold what the rows against a real gateway meet only when their first
 * host is slow.
 */
import { describe, it } from "node:test";
import assert from "node:assert/strict";

import {
  assertEarlierOccurrencesSettled,
  chooseOccurrence,
  reachedTooLate,
  type StoredOccurrence,
} from "./stored-occurrence.js";

// The time the first host is said to have stopped at, and one interval.
const STOPPED_AT = Date.parse("2026-01-01T00:10:00.000Z");
const INTERVAL_MS = 60_000;

/** A stored occurrence of `ordinal`, due `dueAfterStopMs` after the stop. */
function occurrence(ordinal: number, phase: string, dueAfterStopMs: number, more: {
  attempts?: number;
  receipts?: string[];
  actionAtMs?: number | null;
} = {}): StoredOccurrence {
  return {
    schedule: { phase: "active" },
    phase,
    action_at_ms: more.actionAtMs ?? null,
    occurrence: {
      occurrence_id: `occurrence-${ordinal}`,
      schedule_id: "schedule",
      occurrence_ordinal: ordinal,
      due_at_utc: new Date(STOPPED_AT + dueAfterStopMs).toISOString(),
      attempt_count: more.attempts ?? 0,
    },
    receipts: (more.receipts ?? []).map((stage, index) => ({ receipt_id: `receipt-${ordinal}-${index}`, stage })),
    future_pending: 60,
  };
}

/** Three later occurrences an interval apart, the first due `firstDueAfterStopMs` after the stop. */
function later(firstDueAfterStopMs: number, phases: [string, string, string] = ["pending", "pending", "pending"]) {
  return phases.map((phase, index) =>
    occurrence(index + 1, phase, firstDueAfterStopMs + index * INTERVAL_MS,
      phase === "completed" ? { attempts: 1, receipts: ["dispatch_started", "dispatch_accepted", "completed"] } : {}));
}

describe("the stored occurrence a restarted host waits for", () => {
  it("is the first later one when the first host stopped before it came due", () => {
    const chosen = chooseOccurrence(later(59_000), STOPPED_AT);
    assert.equal(chosen.ordinal, 1);
    assert.equal(chosen.target.occurrence.occurrence_id, "occurrence-1");
    assert.equal(chosen.dueAt, STOPPED_AT + 59_000);
    assert.deepEqual(chosen.earlier, []);
  });

  it("is the next one when the first later one came due before the first host had stopped", () => {
    // Still pending, and due two seconds before the row read the clock.
    const chosen = chooseOccurrence(later(-2_000), STOPPED_AT);
    assert.equal(chosen.ordinal, 2);
    assert.equal(chosen.dueAt, STOPPED_AT + 58_000);
    assert.deepEqual(chosen.earlier.map((item) => [item.occurrence.occurrence_ordinal, item.phase]), [[1, "pending"]]);
  });

  it("is not one that is due at the very time the first host had stopped", () => {
    const chosen = chooseOccurrence(later(0), STOPPED_AT);
    assert.equal(chosen.ordinal, 2);
  });

  it("is not one that is no longer pending, whatever its due time", () => {
    const chosen = chooseOccurrence(later(59_000, ["completed", "pending", "pending"]), STOPPED_AT);
    assert.equal(chosen.ordinal, 2);
  });

  it("is the next one when the first host delivered the first later one itself", () => {
    const chosen = chooseOccurrence(later(-20_000, ["completed", "pending", "pending"]), STOPPED_AT);
    assert.equal(chosen.ordinal, 2);
    assert.deepEqual(chosen.earlier.map((item) => [item.occurrence.occurrence_ordinal, item.phase]), [[1, "completed"]]);
  });

  it("is the third when two came due before the first host had stopped", () => {
    const chosen = chooseOccurrence(later(-70_000, ["completed", "pending", "pending"]), STOPPED_AT);
    assert.equal(chosen.ordinal, 3);
    assert.deepEqual(chosen.earlier.map((item) => item.phase), ["completed", "pending"]);
  });

  it("is none, and the row fails, when every later one came due before the first host had stopped", () => {
    assert.throws(() => chooseOccurrence(later(-150_000), STOPPED_AT),
      /none of the occurrences of ordinals 1, 2, 3 was still pending and not yet due/);
  });

  it("is none, and the row fails, when an occurrence before it is neither completed nor pending", () => {
    for (const phase of ["dispatching", "misfired", "delivery_failed"]) {
      assert.throws(() => chooseOccurrence(later(-2_000, [phase, "pending", "pending"]), STOPPED_AT),
        new RegExp(`the occurrence of ordinal 1 was ${phase} when the first host had stopped`));
    }
  });

  it("is none, and the row fails, when a later occurrence is not stored or is not the ordinal asked for", () => {
    const missing = [...later(59_000).slice(0, 2), null];
    assert.throws(() => chooseOccurrence(missing, STOPPED_AT), /the occurrence of ordinal 3 must be stored/);
    assert.throws(() => chooseOccurrence(later(59_000).slice(0, 2), STOPPED_AT), /one occurrence for each later ordinal/);
    const shifted = [occurrence(2, "pending", 59_000), occurrence(3, "pending", 119_000), occurrence(4, "pending", 179_000)];
    assert.throws(() => chooseOccurrence(shifted, STOPPED_AT));
  });
});

describe("the occurrences before the one a restarted host waits for", () => {
  const pending = occurrence(1, "pending", -2_000);
  const misfired = occurrence(1, "misfired", -2_000, { receipts: ["misfired"] });
  const delivered = occurrence(1, "completed", -20_000,
    { attempts: 1, receipts: ["dispatch_started", "dispatch_accepted", "completed"] });

  it("pass when a pending one ended misfired with no attempt, one receipt and no callback", () => {
    assertEarlierOccurrencesSettled([pending], [misfired], ["occurrence-2"]);
  });

  it("pass when one the first host delivered is as it was", () => {
    assertEarlierOccurrencesSettled([delivered], [delivered], ["occurrence-2"]);
  });

  it("pass when there is none", () => {
    assertEarlierOccurrencesSettled([], [], ["occurrence-1"]);
  });

  it("fail when the second host was called back for a pending one", () => {
    assert.throws(() => assertEarlierOccurrencesSettled([pending], [misfired], ["occurrence-1", "occurrence-2"]),
      /must not be called back for the occurrence of ordinal 1/);
  });

  it("fail when the second host was called back for one the first host delivered", () => {
    // As it was in every other way: the callback alone is the fault.
    assert.throws(() => assertEarlierOccurrencesSettled([delivered], [delivered], ["occurrence-1", "occurrence-2"]),
      /must not be called back for the occurrence of ordinal 1/);
  });

  it("fail when a pending one was delivered by the second host", () => {
    assert.throws(() => assertEarlierOccurrencesSettled([pending], [delivered], ["occurrence-2"]),
      /was due a whole interval before the second host started/);
  });

  it("fail when a pending one is still pending, was attempted, has another receipt or a next action", () => {
    const cases = [
      pending,
      occurrence(1, "misfired", -2_000, { attempts: 1, receipts: ["misfired"] }),
      occurrence(1, "misfired", -2_000, { receipts: ["dispatch_started", "misfired"] }),
      occurrence(1, "misfired", -2_000, { receipts: [] }),
      occurrence(1, "misfired", -2_000, { receipts: ["misfired"], actionAtMs: STOPPED_AT }),
    ];
    for (const after of cases) {
      assert.throws(() => assertEarlierOccurrencesSettled([pending], [after], ["occurrence-2"]));
    }
  });

  it("fail when one the first host delivered was attempted again or is no longer completed", () => {
    const delivery = ["dispatch_started", "dispatch_accepted", "completed"];
    const again = occurrence(1, "completed", -20_000, { attempts: 2, receipts: delivery });
    assert.throws(() => assertEarlierOccurrencesSettled([delivered], [again], ["occurrence-2"]));
    // The same one attempt, and another phase.
    const failed = occurrence(1, "delivery_failed", -20_000, { attempts: 1, receipts: delivery });
    assert.throws(() => assertEarlierOccurrencesSettled([delivered], [failed], ["occurrence-2"]));
  });

  it("fail when one is no longer stored, is another occurrence, or the snapshots differ in number", () => {
    assert.throws(() => assertEarlierOccurrencesSettled([pending], [null], ["occurrence-2"]),
      /the occurrence of ordinal 1 must still be stored/);
    const other = { ...misfired, occurrence: { ...misfired.occurrence, occurrence_id: "another" } };
    assert.throws(() => assertEarlierOccurrencesSettled([pending], [other], ["occurrence-2"]));
    assert.throws(() => assertEarlierOccurrencesSettled([pending], [], ["occurrence-2"]),
      /snapshots every occurrence before the row's own/);
  });
});

describe("the failure of the window a restarted host keeps", () => {
  it("names how late the gateway was started and the time within which an occurrence is delivered", () => {
    const message = reachedTooLate(31_005);
    assert.match(message, /started more than 31005 ms after the occurrence's due time/);
    assert.match(message, /more than 30 s after its due time ends misfired, with no callback/);
  });
});
