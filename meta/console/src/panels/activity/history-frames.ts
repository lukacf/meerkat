// The agents' history logs as one frame list for Today and Logs (console v2
// spec B4, B5): every frame the console has loaded per agent (live frames
// and backfilled history pages), concatenated once per change. The console
// keeps one log per identity and bumps its version on every change, so the
// list is rebuilt only when a log's version moves. The same history feeds
// the activity ledger, each frame version once. Pure module (no React).

import { consoleFrameRowKey, createConsoleTimelineDedupe, isNewerFrameVersion, type ConsoleTimelineDedupe } from "../../../../packages/console-core/src/timeline-recovery";
import type { ConsoleFrame } from "../../types";

/** Some events (for example a worker joining the colony) have no chat
 * transcript. Today and Logs need to retain them beyond the short feed.
 * The controller owns this in-memory buffer. Arrival is O(1), and panels
 * share immutable snapshots made only when they actually render. */
export class LiveActivityHistory {
  private entries = new Map<string | number, ConsoleFrame>();
  private anonymous = 0;
  private full: ConsoleFrame[] | null = null;
  private feed: ConsoleFrame[] | null = null;

  constructor(private readonly capacity = 5_000) {}

  add(frame: ConsoleFrame) {
    const key = frame.id ? `${frame.id}\u0000${frame.event}` : ++this.anonymous;
    const held = this.entries.get(key);
    if (held && !isNewerFrameVersion(frame, held)) return;
    this.entries.set(key, frame);
    if (this.entries.size > this.capacity) this.entries.delete(this.entries.keys().next().value!);
    this.full = null;
    this.feed = null;
  }

  history(): ConsoleFrame[] {
    return this.full ??= Array.from(this.entries.values()).reverse();
  }

  recent(): ConsoleFrame[] {
    return this.feed ??= this.history().slice(0, 200);
  }
}

export interface HistoryLogLike {
  readonly events: readonly ConsoleFrame[];
  readonly version: number;
}

interface HistorySource {
  events: readonly ConsoleFrame[];
  version: number;
  length: number;
}
interface HistoryView {
  sources: HistorySource[];
  frames: ConsoleFrame[];
}
const complete = new WeakMap<object, HistoryView>();
const activity = new WeakMap<object, HistoryView>();
const isDelta = (frame: ConsoleFrame) => frame.event === "text_delta" || frame.event === "reasoning_delta";

/** Today and ordinary Logs do not display text fragments. Keep their
 * snapshot stable during streaming, even when another pane is reading
 * every fragment. Logs can still request the complete internal record. */
export function historyFramesOf(logs: Readonly<Record<string, HistoryLogLike>>, includeDeltas = true): ConsoleFrame[] {
  const cache = includeDeltas ? complete : activity;
  const held = cache.get(logs);
  const current = Object.values(logs);
  if (held && held.sources.length === current.length && current.every((log, index) => {
    const source = held.sources[index];
    if (source.events !== log.events) return false;
    const added = log.events.length - source.length;
    if (!added) return source.version === log.version;
    // The arrival array only grows at its end. Any update to an earlier
    // frame also bumps the version, and trimming replaces the array.
    if (includeDeltas || added < 0 || log.version - source.version !== added) return false;
    for (let i = source.length; i < log.events.length; i++) if (!isDelta(log.events[i])) return false;
    source.version = log.version;
    source.length = log.events.length;
    return true;
  })) return held.frames;
  const sources = current.map(({ events, version }) => ({ events, version, length: events.length }));
  const frames: ConsoleFrame[] = [];
  for (const { events } of sources) {
    for (const frame of events) if (includeDeltas || !isDelta(frame)) frames.push(frame);
  }
  cache.set(logs, { sources, frames });
  return frames;
}

/**
 * The agents whose history Today loads first: the most active (recent
 * activity first, then the roster's order), at most `limit`.
 */
export function backfillOrder(
  agents: ReadonlyArray<{ identity: string; lastActivityMs?: number }>,
  limit = 24,
): string[] {
  return agents
    .map((agent, index) => ({ ...agent, index }))
    .filter((agent) => agent.identity && agent.identity !== "_system")
    .sort((a, b) => (b.lastActivityMs ?? 0) - (a.lastActivityMs ?? 0) || a.index - b.index)
    .slice(0, Math.max(0, limit))
    .map((agent) => agent.identity);
}

/** Run `task` over `items`, at most `concurrency` at a time; settles when all have. */
export async function inBatches<T>(items: readonly T[], concurrency: number, task: (item: T) => Promise<unknown>): Promise<void> {
  let next = 0;
  const workers = Array.from({ length: Math.max(1, Math.min(concurrency, items.length)) }, async () => {
    while (next < items.length) {
      const item = items[next++];
      try {
        await task(item);
      } catch {
        // One agent's history failing to load leaves the others.
      }
    }
  });
  await Promise.all(workers);
}

/** What the history feeds: the activity ledger (its ingest only). */
export interface HistoryLedgerSink {
  ingestMany(frames: readonly ConsoleFrame[]): boolean;
}

/** About a day of history for the busiest agents; past it the ledger's own event keys still count each event once. */
const LEDGER_HISTORY_KEYS = 50_000;
const FED = new WeakMap<HistoryLedgerSink, ConsoleTimelineDedupe>();

/**
 * Feed one agent's history page to the activity ledger (Today's turns, the
 * 24 h charts): each frame version once, keyed by its row key, however
 * often the page loads again. A frame without an identity takes the log's.
 * Returns how many frames went in.
 */
export function feedHistoryToLedger(ledger: HistoryLedgerSink, identity: string, frames: readonly ConsoleFrame[]): number {
  let fed = FED.get(ledger);
  if (!fed) {
    fed = createConsoleTimelineDedupe(LEDGER_HISTORY_KEYS);
    FED.set(ledger, fed);
  }
  const fresh: ConsoleFrame[] = [];
  for (const frame of frames) {
    const key = consoleFrameRowKey(frame);
    if (fed.has(key)) continue;
    fed.add(key);
    fresh.push(frame.identity ? frame : { ...frame, identity });
  }
  if (fresh.length) ledger.ingestMany(fresh);
  return fresh.length;
}
