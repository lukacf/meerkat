import type { SingleFlight } from "./single-flight";

/// When the docked WorkGraph panel reads the ledger again.
///
/// Agents at work send signals that the ledger changed many times a second,
/// and every read costs the runtime a pass over the ledger. So the schedule
/// holds at most one refresh in flight and one owed, and between the end of
/// one refresh and the start of the next it keeps a floor: `floorMs`, or
/// `restFactor` times what the last refresh took when that is longer, so a
/// slow runtime is asked less often. A first signal after a quiet time is
/// answered after `settleMs`.
///
/// Two kinds of signal reach it. "ledger": a frame about the work graph
/// itself (a workgraph.* frame, a completed workgraph_* tool call).
/// "activity": any other frame that refreshes the Console's open panels (a
/// turn started, a tool ran); the ledger may have changed without a frame of
/// its own, so such a frame still owes a refresh, at most every
/// `activityFloorMs`. A refresh is told whether a signal about the ledger
/// is among those it answers: only then does its reader count the finished
/// items again for the age of the last count.
///
/// A person's own refresh (the button, or the read after their own change)
/// does not wait here; it tells the schedule that it ended, and the floors
/// count from it too.

/// How long after a first signal the refresh starts.
export const WORKGRAPH_REFRESH_SETTLE_MS = 250;
/// The least time between the end of one refresh and the start of the next
/// that a signal about the ledger owes.
export const WORKGRAPH_REFRESH_FLOOR_MS = 2000;
/// The same for the next that other activity owes.
export const WORKGRAPH_REFRESH_ACTIVITY_FLOOR_MS = 15_000;
/// The rest after a refresh is at least this many times its own duration.
export const WORKGRAPH_REFRESH_REST_FACTOR = 4;

export type WorkGraphRefreshSignal = "ledger" | "activity";

/// What a refresh is told of the signals it answers: whether one of them
/// was about the ledger itself.
export interface WorkGraphRefreshCause {
  ledger: boolean;
}

export interface WorkGraphRefreshClock {
  now(): number;
  /// Runs `run` once after `delayMs`; answers a handle for `clear`.
  set(run: () => void, delayMs: number): unknown;
  clear(handle: unknown): void;
}

export interface WorkGraphRefreshScheduleOptions {
  /// Starts one refresh; settles when it has ended, however it ended.
  refresh: (cause: WorkGraphRefreshCause) => Promise<unknown>;
  clock?: WorkGraphRefreshClock;
  settleMs?: number;
  floorMs?: number;
  activityFloorMs?: number;
  restFactor?: number;
}

export interface WorkGraphRefreshSchedule {
  /// A refresh is owed: the ledger changed ("ledger", the default), or
  /// something else happened that may go with a change ("activity").
  signal(kind?: WorkGraphRefreshSignal): void;
  /// A refresh made outside the schedule ended just now, after `durationMs`.
  ended(durationMs: number): void;
  /// Drops what is owed. A refresh in flight ends on its own and starts no
  /// other; a later signal starts the schedule again.
  stop(): void;
}

const systemClock: WorkGraphRefreshClock = {
  now: () => Date.now(),
  set: (run, delayMs) => setTimeout(run, delayMs),
  clear: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

export function createWorkGraphRefreshSchedule(options: WorkGraphRefreshScheduleOptions): WorkGraphRefreshSchedule {
  const clock = options.clock ?? systemClock;
  const settleMs = options.settleMs ?? WORKGRAPH_REFRESH_SETTLE_MS;
  const floorMs = options.floorMs ?? WORKGRAPH_REFRESH_FLOOR_MS;
  const activityFloorMs = options.activityFloorMs ?? WORKGRAPH_REFRESH_ACTIVITY_FLOOR_MS;
  const restFactor = options.restFactor ?? WORKGRAPH_REFRESH_REST_FACTOR;
  let timer: { handle: unknown; at: number } | null = null;
  let inFlight = false;
  let owed: WorkGraphRefreshSignal | null = null;
  // Whether a signal about the ledger came since the last refresh started:
  // the next refresh answers it, whichever signal planned that refresh.
  let ledgerSignalled = false;
  let lastEnd: number | null = null;
  let lastDuration = 0;

  /// When the refresh a signal of `kind` owes may start.
  const startFor = (kind: WorkGraphRefreshSignal): number => {
    const now = clock.now();
    if (lastEnd === null) return now + settleMs;
    const rest = Math.max(kind === "ledger" ? floorMs : activityFloorMs, restFactor * lastDuration);
    return Math.max(now + settleMs, lastEnd + rest);
  };
  const plan = (kind: WorkGraphRefreshSignal) => {
    const at = startFor(kind);
    if (timer) {
      // The refresh already planned comes first: it answers this signal too.
      if (timer.at <= at) return;
      clock.clear(timer.handle);
      timer = null;
    }
    const planned = { handle: null as unknown, at };
    timer = planned;
    planned.handle = clock.set(() => {
      if (timer !== planned) return;
      timer = null;
      run();
    }, Math.max(0, at - clock.now()));
  };
  const run = () => {
    inFlight = true;
    const started = clock.now();
    const cause: WorkGraphRefreshCause = { ledger: ledgerSignalled };
    ledgerSignalled = false;
    const done = () => {
      inFlight = false;
      lastEnd = clock.now();
      lastDuration = Math.max(0, lastEnd - started);
      if (owed) {
        const kind = owed;
        owed = null;
        plan(kind);
      }
    };
    let flight: Promise<unknown>;
    try {
      flight = Promise.resolve(options.refresh(cause));
    } catch (error) {
      flight = Promise.reject(error);
    }
    flight.then(done, done);
  };

  return {
    signal(kind = "ledger") {
      if (kind === "ledger") ledgerSignalled = true;
      if (inFlight) {
        owed = owed === "ledger" || kind === "ledger" ? "ledger" : "activity";
        return;
      }
      plan(kind);
    },
    ended(durationMs) {
      lastEnd = clock.now();
      lastDuration = Math.max(0, durationMs);
      // A refresh planned before this one ended waits for the floor behind it.
      if (timer) {
        // An earlier activity timer can absorb a ledger signal without
        // moving. Preserve that signal's priority when recalculating the floor.
        const kind = ledgerSignalled ? "ledger" : "activity";
        clock.clear(timer.handle);
        timer = null;
        plan(kind);
      }
    },
    stop() {
      owed = null;
      ledgerSignalled = false;
      if (timer) {
        clock.clear(timer.handle);
        timer = null;
      }
    },
  };
}

export type WorkGraphReadMode = "person" | "owed" | "more";

/** A slow snapshot can collect several requests for the next read. Use the
 * newest reader, but keep the strongest request. A manual refresh includes
 * counts and activity. A signal needs a new snapshot. Only a page extension
 * on its own can reuse the previous cursor. Page limits are already updated
 * when the read starts. */
export function createWorkGraphReadQueue(run: SingleFlight, runtimeKey: string) {
  let manual = false;
  let restart = false;
  let ledger = false;
  // During a read, manual describes the next queued request only.
  const manualQueued = () => manual;
  return (
    mode: WorkGraphReadMode, changed: boolean,
    read: (by: WorkGraphReadMode, signal: boolean, manualQueued: () => boolean) => Promise<void>,
  ) => {
    manual ||= mode === "person";
    restart ||= mode !== "more";
    ledger ||= changed;
    return run(`workgraph:${runtimeKey}`, () => {
      const by = manual ? "person" : restart ? "owed" : "more";
      const signal = ledger;
      manual = restart = ledger = false;
      return read(by, signal, manualQueued);
    });
  };
}
