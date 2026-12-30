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
  /** Only ordinary activity needs a private copy without fragments. */
  visible?: ConsoleFrame[];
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
  const sources = held?.sources ?? [];
  let changed = sources.length !== current.length;
  sources.length = current.length;
  for (let index = 0; index < current.length; index++) {
    const { events, version } = current[index];
    const source = sources[index];
    const length = events.length;
    if (source?.events === events) {
      const added = length - source.length;
      if (!added && source.version === version) continue;
      // Appends extend the arrival array and bump its version once each.
      // A replacement or trim must take the full path for this agent.
      if (source.visible && added > 0 && version - source.version === added) {
        for (let i = source.length; i < length; i++) {
          if (isDelta(events[i])) continue;
          source.visible.push(events[i]);
          changed = true;
        }
        source.length = length;
        source.version = version;
        continue;
      }
    }
    changed = true;
    sources[index] = { events, version, length, visible: includeDeltas ? undefined : events.filter(frame => !isDelta(frame)) };
  }
  if (!changed && held) return held.frames;
  // Copy references once in agent order. Neither a growing source array
  // nor the filtered cache may change a paused reader's snapshot.
  let size = 0;
  for (const source of sources) size += source.visible?.length ?? source.length;
  const frames = new Array<ConsoleFrame>(size);
  let index = 0;
  for (const source of sources) {
    const items = source.visible ?? source.events;
    for (let i = 0; i < items.length; i++) frames[index++] = items[i];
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
