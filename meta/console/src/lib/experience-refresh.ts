import type { ConsoleAgent } from "../types";
import { isAgentWorking } from "./agent-status";
import { createSingleFlight } from "./single-flight";

/** Frames update the live transcript, phase and activity immediately.
 * Reading the whole roster, modules and every open panel is much more
 * expensive. Settle short bursts and pace sustained activity, always
 * answering the last event even if the colony goes quiet. */
const ACTIVITY = new Set([
  "interaction_started", "run_started", "interaction_complete", "interaction_failed",
  "tool_call_requested", "tool_call", "tool_result_received", "tool_execution_started",
  "tool_execution_completed", "server_tool_content",
]);
const CHANGES = new Set([
  "state_changed", "member_ready", "member_retired", "topology_updated", "gating_decision", "route_changed",
]);

export type ExperienceSignal = "activity" | "change";

export function experienceSignal(event: string): ExperienceSignal | null {
  return ACTIVITY.has(event) ? "activity" : CHANGES.has(event) ? "change" : null;
}

const SETTLE_MS = 150;
const ACTIVITY_INTERVAL_MS = 2_000;

/** The independent single flights handle overlap with slow responses.
 * Only delay starting another round of activity reads. A change to the
 * roster, permissions, routing or approvals can always bring it forward. */
export function createExperienceRefresh(refresh: (signal: ExperienceSignal) => void) {
  let lastStart = -Infinity;
  let planned: { timer: number; at: number; signal: ExperienceSignal } | undefined;
  return {
    schedule(signal: ExperienceSignal = "change", visibleTurn = false) {
      const now = performance.now();
      const at = signal === "change" || visibleTurn ? now + SETTLE_MS : Math.max(now + SETTLE_MS, lastStart + ACTIVITY_INTERVAL_MS);
      if (planned) {
        if (signal === "change") planned.signal = signal;
        if (planned.at <= at) return;
        window.clearTimeout(planned.timer);
      }
      const timer = window.setTimeout(() => {
        if (!planned || planned.timer !== timer) return;
        const reason = planned.signal;
        planned = undefined;
        lastStart = performance.now();
        refresh(reason);
      }, at - now);
      planned = { timer, at, signal };
    },
    stop() {
      if (planned) window.clearTimeout(planned.timer);
      planned = undefined;
      lastStart = -Infinity;
    },
  };
}

/** A completion can reach the console before the owner's progress record
 * closes its run. Let the usual paced read land first. If it still shows a
 * finished agent working, ask once more for just the roster. A burst shares
 * one check, even when hundreds of different agents finish together. */
export function createCompletionCheck(
  current: () => readonly ConsoleAgent[] | Promise<readonly ConsoleAgent[]>,
  reload: () => Promise<unknown>,
) {
  const finished = new Map<string, number>();
  const settleMs = 500;
  let timer: number | undefined;
  function schedule() {
    if (timer !== undefined || !finished.size) return;
    timer = window.setTimeout(async () => {
      // A completion just before the check needs its own settling time.
      // Keep later completions, including ones received during a slow read.
      const cutoff = performance.now() - settleMs;
      try {
        if (!finished.size) return;
        const agents = await current();
        const stillWorking = agents.some(agent => {
          const at = finished.get(agent.identity || agent.member_id);
          return at !== undefined && at <= cutoff && isAgentWorking(agent);
        });
        if (stillWorking) await reload();
      } catch {
        // If a read fails the periodic poll remains the fallback.
      } finally {
        for (const [id, at] of finished) if (at <= cutoff) finished.delete(id);
        timer = undefined;
        schedule();
      }
    }, ACTIVITY_INTERVAL_MS + settleMs);
  }
  return {
    ended(identity: string) {
      finished.set(identity, performance.now());
      schedule();
    },
    started(identity: string) {
      finished.delete(identity);
    },
    stop() {
      if (timer !== undefined) window.clearTimeout(timer);
      finished.clear();
    },
  };
}

/** A slow panel can already have a trailing query queued when another
 * event schedules a paced refresh. Count a read only if it actually starts
 * after the latest event. A delayed activity tick may share that read.
 * Explicit actions and changes to permissions or membership always run. */
export function createPanelRefreshFlight() {
  const flight = createSingleFlight();
  let pending: Map<string, Promise<void>> | undefined;
  return {
    noteEvent() {
      pending = new Map();
    },
    finishEvent() {
      pending = undefined;
    },
    run(key: string, task: () => Promise<void>, signal?: ExperienceSignal): Promise<void> {
      const covered = signal === "activity" && pending?.get(key);
      if (covered) return covered;
      return flight(key, () => {
        // Track keys only while the timer is pending. Long-lived consoles
        // need not retain a promise for every identity ever inspected.
        const reads = pending;
        const request = task();
        if (!reads) return request;
        reads.set(key, request);
        void request.catch(() => {
          if (reads.get(key) === request) reads.delete(key);
        });
        return request;
      });
    },
  };
}
