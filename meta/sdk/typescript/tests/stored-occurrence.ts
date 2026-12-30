/**
 * Which stored occurrence a row that restarts its host waits for, and what
 * became of the occurrences before it.
 *
 * A source runner's schedule fires every 60 s, the shortest interval a
 * gateway takes. Its first occurrence is due when the schedule is made. A
 * row seeds the schedule with one host, stops that host, and starts a second
 * host once a later occurrence has come due with no host running.
 *
 * The row does not assume how long its first host took. It takes the first
 * occurrence that was still pending, and not yet due, when the first host
 * had stopped: no host ran when that one came due, however slow the first
 * host was. An occurrence before it is expected in one of two states. It is
 * completed: the first host delivered it, because it came due while that
 * host ran. Or it is still pending: it came due as the first host's gateway
 * stopped or after, before the row read the clock. The second host starts a
 * whole interval after a pending one's due time, long past the time within
 * which a late occurrence is still delivered, so it ends `misfired` and no
 * callback is sent for it. In any other state the row fails: it does not
 * cover an occurrence that its first host's stop caught in flight, or that
 * its first host gave up.
 *
 * One dependence on the clock is left, and `reachedTooLate` names it: the
 * second host's gateway must reach the row's occurrence within `GRACE_MS` of
 * its due time, or that occurrence ends `misfired` too.
 */
import assert from "node:assert/strict";

/** What `fixtures/read-schedule-outcome.py` prints for one stored occurrence. */
export interface StoredOccurrence {
  schedule: { phase: string };
  phase: string;
  action_at_ms: number | null;
  occurrence: {
    occurrence_id: string;
    schedule_id: string;
    occurrence_ordinal: number;
    due_at_utc: string;
    attempt_count: number;
    last_receipt?: { receipt_id: string };
    failure_class?: string;
  };
  receipts: Array<{ receipt_id: string; stage: string; failure_class?: string; detail?: string }>;
  future_pending: number;
}

/**
 * The ordinals after the first whose occurrences a host snapshots when it
 * has stopped. Three are more than enough: a first host is given less than
 * two intervals to run, so the occurrence of ordinal 2 is not yet due when
 * it has stopped.
 */
export const LATER_ORDINALS = [1, 2, 3] as const;

/**
 * How long after its due time a pending occurrence is still delivered. A
 * source runner's schedule has the `skip` misfire policy, whose window this
 * is. A host that reaches the occurrence later marks it `misfired` and sends
 * no callback.
 */
export const GRACE_MS = 30_000;

export interface ChosenOccurrence {
  /** The occurrence the row waits for. */
  target: StoredOccurrence;
  ordinal: number;
  dueAt: number;
  /** The occurrences of the ordinals between the first and the target. */
  earlier: StoredOccurrence[];
}

/**
 * The first of `later` that was still pending, and not yet due, at
 * `stoppedAt`. `later` is what the first host snapshot after its gateway had
 * stopped, one occurrence for each of `LATER_ORDINALS`, and `stoppedAt` is a
 * time at which that host's process had ended.
 */
export function chooseOccurrence(later: Array<StoredOccurrence | null>, stoppedAt: number): ChosenOccurrence {
  assert.equal(later.length, LATER_ORDINALS.length, "the first host snapshots one occurrence for each later ordinal");
  const stored = later.map((item, index) => {
    assert.ok(item, `the occurrence of ordinal ${LATER_ORDINALS[index]} must be stored when the first host has stopped`);
    assert.equal(item.occurrence.occurrence_ordinal, LATER_ORDINALS[index]);
    return item;
  });
  const index = stored.findIndex((item) =>
    item.phase === "pending" && Date.parse(item.occurrence.due_at_utc) > stoppedAt);
  assert.notEqual(index, -1,
    `none of the occurrences of ordinals ${LATER_ORDINALS.join(", ")} was still pending and not yet due ` +
    "when the first host had stopped: the first host took too long for this row");
  const earlier = stored.slice(0, index);
  for (const item of earlier) {
    // Delivered by the first host, or due after its gateway had stopped.
    // Any other state is not covered by this row: an occurrence the stop
    // caught in flight, or one the first host gave up while it ran.
    assert.ok(item.phase === "completed" || item.phase === "pending",
      `the occurrence of ordinal ${item.occurrence.occurrence_ordinal} was ${item.phase} when the first host had ` +
      "stopped: neither delivered by that host nor still pending, and this row does not cover what became of it");
  }
  const target = stored[index];
  return { target, ordinal: LATER_ORDINALS[index], dueAt: Date.parse(target.occurrence.due_at_utc), earlier };
}

/**
 * What became of the occurrences before the row's own, once the second host
 * has stopped. `before` is `ChosenOccurrence.earlier`, `after` the same
 * ordinals as the second host snapshot them, and `callbacks` the ids of the
 * occurrences the second host was called back for.
 */
export function assertEarlierOccurrencesSettled(
  before: StoredOccurrence[],
  after: Array<StoredOccurrence | null>,
  callbacks: string[],
): void {
  assert.equal(after.length, before.length, "the second host snapshots every occurrence before the row's own");
  for (const [index, was] of before.entries()) {
    const now = after[index];
    const ordinal = was.occurrence.occurrence_ordinal;
    assert.ok(now, `the occurrence of ordinal ${ordinal} must still be stored`);
    assert.equal(now.occurrence.occurrence_id, was.occurrence.occurrence_id);
    assert.equal(callbacks.includes(was.occurrence.occurrence_id), false,
      `the second host must not be called back for the occurrence of ordinal ${ordinal}`);
    if (was.phase === "completed") {
      // The first host delivered it; the second host leaves it as it was.
      assert.equal(now.phase, "completed");
      assert.equal(now.occurrence.attempt_count, was.occurrence.attempt_count);
      continue;
    }
    // It came due with no host running, a whole interval before the second
    // host started: too late to be delivered, so it is marked and not sent.
    assert.equal(now.phase, "misfired", `the occurrence of ordinal ${ordinal} was due a whole interval before the second host started`);
    assert.equal(now.occurrence.attempt_count, 0);
    assert.equal(now.action_at_ms, null);
    assert.deepEqual(now.receipts.map((receipt) => receipt.stage), ["misfired"]);
  }
}

/**
 * The failure of the one dependence on the clock these rows keep: the second
 * host's gateway was started more than `lateMs` after the occurrence's due
 * time and did not reach the occurrence within `GRACE_MS` of it.
 */
export function reachedTooLate(lateMs: number): string {
  return `the second host's gateway reached the stored occurrence too late. The gateway was started more than ${lateMs} ms ` +
    `after the occurrence's due time, and an occurrence that is reached more than ${GRACE_MS / 1000} s after its due time ` +
    "ends misfired, with no callback. This row needs the second host's gateway to be up within that time.";
}
