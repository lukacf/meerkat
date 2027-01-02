import { describe, expect, it, vi } from "vitest";

import { migrateConsoleWorkbenchTarget } from "@console-core";
import { createHttpConsoleTransport as sharedTransport } from "../../../packages/console-core/src/headless";
import { ensureAbortSignalAny } from "./fixtures/two-root-gateway";
import { CONSOLE_COMMAND_NAMES, createHttpConsoleTransport } from "./headless";
import { createSingleFlight } from "./single-flight";
import {
  createWorkGraphReadQueue,
  createWorkGraphRefreshSchedule,
  WORKGRAPH_REFRESH_ACTIVITY_FLOOR_MS,
  WORKGRAPH_REFRESH_FLOOR_MS,
  WORKGRAPH_REFRESH_REST_FACTOR,
  WORKGRAPH_REFRESH_SETTLE_MS,
  type WorkGraphRefreshClock,
} from "./workgraph-refresh";

// When the docked WorkGraph panel reads the ledger again after a signal that
// it changed. Agents at work send such signals many times a second, and each
// read costs the runtime a pass over the ledger, so: at most one refresh in
// flight and one owed, and between the end of one and the start of the next a
// floor that grows with what the last one cost.

/// A clock the row moves by hand: timers run in order as time passes them.
function fakeClock() {
  let now = 0;
  let nextId = 1;
  const timers = new Map<number, { at: number; run: () => void }>();
  const flush = async () => {
    for (let turn = 0; turn < 8; turn += 1) await Promise.resolve();
  };
  const clock: WorkGraphRefreshClock = {
    now: () => now,
    set: (run, delayMs) => {
      const id = nextId;
      nextId += 1;
      timers.set(id, { at: now + delayMs, run });
      return id;
    },
    clear: (handle) => {
      timers.delete(handle as number);
    },
  };
  return {
    clock,
    now: () => now,
    pending: () => timers.size,
    /// Moves time forward by `ms`, running each timer that comes due.
    async advance(ms: number) {
      const end = now + ms;
      for (;;) {
        const due = [...timers.entries()]
          .filter(([, timer]) => timer.at <= end)
          .sort((left, right) => left[1].at - right[1].at || left[0] - right[0])[0];
        if (!due) break;
        timers.delete(due[0]);
        now = due[1].at;
        due[1].run();
        await flush();
      }
      now = end;
      await flush();
    },
  };
}

/// A schedule over the fake clock whose refresh takes `durationMs` (the
/// next duration can be changed) and records when each one started.
function harness(durationMs: number) {
  const time = fakeClock();
  const starts: number[] = [];
  /// What each refresh was told of the signals it answers.
  const causes: Array<{ ledger: boolean }> = [];
  const state = { durationMs, fail: false };
  const schedule = createWorkGraphRefreshSchedule({
    clock: time.clock,
    refresh: (cause) => {
      starts.push(time.now());
      causes.push(cause);
      const failing = state.fail;
      return new Promise<void>((resolve, reject) => {
        time.clock.set(() => (failing ? reject(new Error("the read failed")) : resolve()), state.durationMs);
      });
    },
  });
  return { ...time, starts, causes, state, schedule };
}

describe("the WorkGraph panel's refresh schedule", () => {
  it("has the settle time, the floors and the rest factor it documents", () => {
    expect(WORKGRAPH_REFRESH_SETTLE_MS).toBe(250);
    expect(WORKGRAPH_REFRESH_FLOOR_MS).toBe(2000);
    expect(WORKGRAPH_REFRESH_ACTIVITY_FLOOR_MS).toBe(15_000);
    expect(WORKGRAPH_REFRESH_REST_FACTOR).toBe(4);
  });

  it("answers a first signal after a quiet time a quarter of a second later", async () => {
    const { schedule, starts, advance } = harness(400);
    schedule.signal();
    await advance(249);
    expect(starts).toEqual([]);
    await advance(1);
    expect(starts).toEqual([250]);
  });

  it("collects a pair of ledger signals 150 ms apart in a single read", async () => {
    const { schedule, starts, causes, advance, pending } = harness(50);
    schedule.signal("ledger");
    await advance(150);
    schedule.signal("ledger");
    expect(pending()).toBe(1);
    await advance(60_000);
    expect(starts).toEqual([250]);
    expect(causes).toEqual([{ ledger: true }]);
  });

  it.each([[300, 2000], [3000, 12_000]])(
    "keeps ledger priority when a concurrent %i ms read ends before a shared activity timer fires",
    async (duration, rest) => {
      const { schedule, starts, causes, advance } = harness(50);
      schedule.signal("activity");
      await advance(200);
      schedule.signal("ledger");
      await advance(25);
      schedule.ended(duration);
      await advance(60_000);
      expect(starts).toEqual([225 + rest]);
      expect(causes).toEqual([{ ledger: true }]);
    },
  );

  it("starts six refreshes for a burst of 200 signals in ten seconds", async () => {
    const { schedule, starts, advance, pending } = harness(400);
    // A signal every 50 ms for ten seconds, each refresh taking 400 ms.
    for (let at = 0; at < 10_000; at += 50) {
      schedule.signal();
      await advance(50);
    }
    await advance(60_000);
    // One a quarter of a second after the first signal, then one every
    // floor after the last one ended, and a last one for the signals that
    // arrived while the fifth was in flight.
    expect(starts).toEqual([250, 2650, 5050, 7450, 9850, 12_250]);
    expect(pending()).toBe(0);
  });

  it("starts exactly one more refresh for the signals that arrive during one", async () => {
    const { schedule, starts, advance } = harness(400);
    schedule.signal();
    await advance(300);
    for (let count = 0; count < 25; count += 1) schedule.signal();
    await advance(60_000);
    expect(starts).toEqual([250, 2650]);
  });

  it("rests four times as long as a slow refresh took before the next", async () => {
    const { schedule, starts, advance } = harness(3000);
    schedule.signal();
    await advance(1000);
    schedule.signal();
    await advance(60_000);
    // The first ended at 3250 after 3000 ms: the next waits 12 000 ms.
    expect(starts).toEqual([250, 15_250]);
  });

  it("makes a signal soon after a refresh wait for the floor", async () => {
    const { schedule, starts, advance } = harness(400);
    schedule.signal();
    await advance(1000);
    expect(starts).toEqual([250]);
    schedule.signal();
    await advance(60_000);
    expect(starts).toEqual([250, 2650]);
  });

  it("makes a signal long after the last refresh wait only the settle time", async () => {
    const { schedule, starts, advance } = harness(400);
    schedule.signal();
    await advance(60_000);
    schedule.signal();
    await advance(60_000);
    expect(starts).toEqual([250, 60_250]);
  });

  it("counts the floor from a refresh a person made, too", async () => {
    const { schedule, starts, advance } = harness(400);
    await advance(5000);
    // The person's own refresh ended now and took 300 ms.
    schedule.ended(300);
    await advance(100);
    schedule.signal();
    await advance(60_000);
    expect(starts).toEqual([7000]);
  });

  it("moves a refresh it had planned behind the floor of a person's refresh that ended first", async () => {
    const { schedule, starts, advance } = harness(400);
    schedule.signal();
    await advance(100);
    schedule.ended(100);
    await advance(60_000);
    expect(starts).toEqual([2100]);
  });

  it("owes other activity a refresh at most every fifteen seconds", async () => {
    const { schedule, starts, advance } = harness(400);
    // A frame that is not about the ledger every 50 ms for forty seconds.
    for (let at = 0; at < 40_000; at += 50) {
      schedule.signal("activity");
      await advance(50);
    }
    await advance(60_000);
    expect(starts).toEqual([250, 15_650, 31_050, 46_450]);
  });

  it("brings a refresh that activity planned forward for a signal about the ledger", async () => {
    const { schedule, starts, advance } = harness(400);
    schedule.signal();
    await advance(1000);
    schedule.signal("activity");
    await advance(100);
    schedule.signal("ledger");
    await advance(60_000);
    expect(starts).toEqual([250, 2650]);
  });

  it("does not let activity delay a refresh that a signal about the ledger planned", async () => {
    const { schedule, starts, advance } = harness(400);
    schedule.signal();
    await advance(1000);
    schedule.signal("ledger");
    schedule.signal("activity");
    await advance(60_000);
    expect(starts).toEqual([250, 2650]);
  });

  it("starts the refresh a signal about the ledger owes after one that activity owed in flight", async () => {
    const { schedule, starts, advance } = harness(400);
    schedule.signal();
    await advance(300);
    schedule.signal("activity");
    schedule.signal("ledger");
    schedule.signal("activity");
    await advance(60_000);
    // Owed by the ledger's signal: the short floor, not the long one.
    expect(starts).toEqual([250, 2650]);
  });

  it("tells each refresh whether a signal about the ledger is among those it answers", async () => {
    const { schedule, causes, advance } = harness(400);
    // Activity alone.
    schedule.signal("activity");
    await advance(1000);
    expect(causes).toEqual([{ ledger: false }]);
    // Activity planned the next one, and a signal about the ledger came
    // before it started: the refresh answers both.
    await advance(20_000);
    schedule.signal("activity");
    await advance(100);
    schedule.signal("ledger");
    await advance(1000);
    expect(causes).toEqual([{ ledger: false }, { ledger: true }]);
    // A signal about the ledger during a refresh belongs to the next one,
    // and once answered it is not told again.
    await advance(20_000);
    schedule.signal("activity");
    await advance(300);
    schedule.signal("ledger");
    await advance(20_000);
    schedule.signal("activity");
    await advance(1000);
    expect(causes).toEqual([{ ledger: false }, { ledger: true }, { ledger: false }, { ledger: true }, { ledger: false }]);
  });

  it("keeps going after a refresh that failed", async () => {
    const { schedule, starts, advance, state } = harness(400);
    state.fail = true;
    schedule.signal();
    await advance(1000);
    state.fail = false;
    schedule.signal();
    await advance(60_000);
    expect(starts).toEqual([250, 2650]);
  });

  it("drops what was owed when it is stopped, and starts again for a later signal", async () => {
    const { schedule, starts, advance, pending } = harness(400);
    schedule.signal();
    schedule.stop();
    expect(pending()).toBe(0);
    await advance(10_000);
    expect(starts).toEqual([]);
    schedule.signal();
    await advance(1000);
    expect(starts).toEqual([10_250]);
  });

  it("starts nothing that was owed by a refresh in flight when it is stopped", async () => {
    const { schedule, starts, advance } = harness(400);
    schedule.signal();
    await advance(300);
    schedule.signal();
    schedule.stop();
    await advance(60_000);
    expect(starts).toEqual([250]);
  });
});

describe("queued WorkGraph reads", () => {
  it("distinguishes a pending manual refresh from signals and clears it on the trailing read", async () => {
    const run = createWorkGraphReadQueue(createSingleFlight(), "team");
    let release!: () => void;
    let queued!: () => boolean;
    const pending = run("person", false, async (_mode, _signal, manualQueued) => {
      queued = manualQueued;
      await new Promise<void>(resolve => { release = resolve; });
    });
    const modes: string[] = [];
    const trailing = (mode: "owed" | "more" | "person") => run(mode, true, async (by, _signal, manualQueued) => {
      expect(manualQueued()).toBe(false);
      modes.push(by);
    });
    const requests = [trailing("owed"), trailing("more")];
    expect(queued()).toBe(false);
    requests.push(trailing("person"), trailing("owed"));
    expect(queued()).toBe(true);
    expect(modes).toEqual([]);
    release();
    await Promise.all([pending, ...requests]);
    expect(modes).toEqual(["person"]);
  });

  it.each([
    ["person", "owed", "person"],
    ["person", "more", "person"],
    ["more", "person", "person"],
    ["owed", "more", "owed"],
    ["more", "more", "more"],
  ] as const)("runs a queued %s and %s as one %s using the latest reader", async (first, last, expected) => {
    const run = createWorkGraphReadQueue(createSingleFlight(), "delivery");
    const calls: unknown[] = [];
    let release!: () => void;
    const pending = run("owed", false, () => new Promise(resolve => { release = resolve; }));
    const early = run(first, first === "owed", async () => { calls.push("stale"); });
    const latest = run(last, false, async (mode, changed) => { calls.push([mode, changed]); });
    expect(calls).toEqual([]);
    release();
    await Promise.all([pending, early, latest]);
    expect(calls).toEqual([[expected, first === "owed"]]);
    await run("more", false, async (mode, changed) => { calls.push([mode, changed]); });
    expect(calls.at(-1)).toEqual(["more", false]);
  });
});

for (const [name, create] of [["stock", createHttpConsoleTransport], ["shared", sharedTransport]] as const) {
  describe(`${name} WorkGraph snapshot`, () => {
    const target = migrateConsoleWorkbenchTarget({ id: "workgraph", kind: "meta/workgraph", title: "WorkGraph" })!;
    const request = { command: CONSOLE_COMMAND_NAMES.workgraphSnapshot, target, expectedCallerScope: "viewer" };

    it("keeps a caller abort distinct and frees the queue after an unsent read", async () => {
      const transport = create({ baseUrl: "http://gateway.test" });
      const read = createWorkGraphReadQueue(createSingleFlight(), "team");
      const caller = new AbortController();
      const restore = ensureAbortSignalAny();
      const fetchSnapshot = vi.fn(async (_url: unknown, init: RequestInit) => new Response(new ReadableStream({
        start(body) {
          init.signal!.addEventListener("abort", () => body.error(init.signal!.reason), { once: true });
        },
      })));
      vi.stubGlobal("fetch", fetchSnapshot);
      vi.useFakeTimers();
      try {
        const run = () => read("person", false, async () => {
          await transport.executeCommand!({ ...request, signal: caller.signal });
        });
        const pending = run();
        await vi.advanceTimersByTimeAsync(0);
        expect(fetchSnapshot).toHaveBeenCalledTimes(1);
        caller.abort();
        await expect(pending).rejects.toBe(caller.signal.reason);
        // Already aborted at dispatch. No request goes out and the next trigger can run.
        await expect(run()).rejects.toBe(caller.signal.reason);
        expect(fetchSnapshot).toHaveBeenCalledTimes(1);
        fetchSnapshot.mockResolvedValueOnce(Response.json({ result: { items: [] } }));
        await read("owed", true, async () => {
          expect((await transport.executeCommand!(request)).result).toEqual({ items: [] });
        });
        expect(fetchSnapshot).toHaveBeenCalledTimes(2);
      } finally {
        restore();
        vi.unstubAllGlobals();
        vi.useRealTimers();
      }
    });

    it.each([200, 503])("releases a stalled HTTP %i body and services one owed refresh", async (status) => {
      vi.useFakeTimers();
      const transport = create({ baseUrl: "http://gateway.test", fetchTimeoutMs: 25 });
      const read = createWorkGraphReadQueue(createSingleFlight(), "team");
      const results: unknown[] = [];
      const failures: unknown[] = [];
      const fetchSnapshot = vi.fn(async (_url: unknown, init: RequestInit) => {
        if (fetchSnapshot.mock.calls.length > 1) return Response.json({ result: { items: [] } });
        // As with fetch, headers arrive immediately and abort errors the open body.
        return new Response(new ReadableStream({
          start(body) {
            init.signal!.addEventListener("abort", () => body.error(init.signal!.reason), { once: true });
          },
        }), { status });
      });
      vi.stubGlobal("fetch", fetchSnapshot);
      const schedule = createWorkGraphRefreshSchedule({
        settleMs: 1, floorMs: 0, restFactor: 0,
        refresh: ({ ledger }) => read("owed", ledger, async () => {
          results.push((await transport.executeCommand!(request)).result);
        }).catch(error => { failures.push(error); }),
      });
      try {
        schedule.signal();
        await vi.advanceTimersByTimeAsync(1);
        expect(fetchSnapshot).toHaveBeenCalledTimes(1);
        const init = fetchSnapshot.mock.calls[0][1];
        expect(JSON.parse(String(init.body)).method).toBe("meta/workgraph/snapshot");
        schedule.signal();
        schedule.signal();
        await vi.advanceTimersByTimeAsync(24);
        expect(init.signal!.aborted).toBe(false);
        expect(fetchSnapshot).toHaveBeenCalledTimes(1);
        await vi.advanceTimersByTimeAsync(1);
        expect(init.signal!.aborted).toBe(true);
        expect(failures).toMatchObject([{ transportFailure: "timeout", timeoutMs: 25 }]);
        expect(results).toEqual([]);
        await vi.advanceTimersByTimeAsync(100);
        expect(fetchSnapshot).toHaveBeenCalledTimes(2);
        expect(results).toEqual([{ items: [] }]);
      } finally {
        schedule.stop();
        vi.unstubAllGlobals();
        vi.useRealTimers();
      }
    });
  });
}
