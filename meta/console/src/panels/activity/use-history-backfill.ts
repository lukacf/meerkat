// Today and Logs share recent history. Loading a new pane, a direct
// selection, or another batch must not multiply gateway concurrency.
import React from "react";
import type { ConsoleAgent } from "../../types";
import { backfillOrder } from "./history-frames";

export const BACKFILL_AGENTS = 24;
const BACKFILL_CONCURRENCY = 4;

/** False means the agent's mob isn't loaded and no request was made. */
export type HistoryLoader = (identity: string) => Promise<boolean | void | "limited" | "unavailable">;

type ReadState = "pending" | "read" | "limited" | "held" | "unavailable" | "failed";
const EMPTY: ReadonlyMap<string, ReadState> = new Map();
const empty = () => EMPTY;
const noSubscription = () => () => {};

class RecentHistory {
  private states = new Map<string, ReadState>();
  private listeners = new Set<() => void>();
  private waiting: string[] = [];
  private active = 0;
  private changes = 0;
  private published = EMPTY;
  // Keep the scope control available after a retry, including when a
  // small roster no longer has a warning and its popover is still open.
  showCoverage = false;
  constructor(private load: HistoryLoader) {}

  snapshot = () => this.published;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  private publish() {
    this.changes = 0;
    this.published = new Map(this.states);
    for (const listener of this.listeners) listener();
  }

  heldIn(roster: readonly string[]) {
    return roster.filter(key => this.states.get(key) === "held");
  }

  request(identities: readonly string[], force = false, first?: string) {
    let added = 0;
    for (const key of identities) {
      const state = this.states.get(key);
      // A held agent can become readable when its mob or the roster
      // changes. A refusal waits for an explicit retry or refresh.
      if (state === "pending" || (!force && state && state !== "held")) continue;
      this.states.set(key, "pending");
      this.waiting.push(key);
      added++;
    }
    if (first) {
      const index = this.waiting.indexOf(first);
      if (index > 0) this.waiting.unshift(...this.waiting.splice(index, 1));
    }
    if (!added) return;
    this.publish();
    this.pump();
  }

  private pump() {
    while (this.active < BACKFILL_CONCURRENCY && this.waiting.length) {
      this.active++;
      void this.read(this.waiting.shift()!);
    }
  }

  private async read(key: string) {
    try {
      const answer = await this.load(key);
      this.states.set(key, answer === false ? "held" : typeof answer === "string" ? answer : "read");
    } catch {
      this.states.set(key, "failed");
    }
    if (this.states.get(key) !== "read") this.showCoverage = true;
    this.active--;
    this.pump();
    // Bound rerenders while pages arrive. The final result is never delayed.
    if (++this.changes >= BACKFILL_CONCURRENCY || this.active === 0) this.publish();
  }
}

const shared = new WeakMap<HistoryLoader, RecentHistory>();
function historyFor(loader: HistoryLoader) {
  let history = shared.get(loader);
  if (!history) {
    history = new RecentHistory(loader);
    shared.set(loader, history);
  }
  return history;
}

export function useHistoryBackfill(
  agents: readonly ConsoleAgent[] | undefined,
  loadHistory: HistoryLoader | undefined,
  /** A mob can load without changing a row of the roster. */
  loadedMobs?: string,
  /** A direct selection can request one history outside the initial set. */
  selected?: string,
) {
  const history = loadHistory ? historyFor(loadHistory) : undefined;
  const states = React.useSyncExternalStore(history?.subscribe ?? noSubscription, history?.snapshot ?? empty, empty);
  const roster = React.useMemo(() => {
    const keys = (agents ?? []).map(agent => ({
      identity: (agent.identity || agent.member_id || "").trim(),
      lastActivityMs: agent.last_activity_ms,
    }));
    return [...new Set(backfillOrder(keys, keys.length))];
  }, [agents]);
  const recent = React.useMemo(() => {
    const keys = roster.slice(0, BACKFILL_AGENTS);
    if (selected && !keys.includes(selected) && roster.includes(selected)) keys.push(selected);
    return keys;
  }, [roster, selected]);

  React.useEffect(() => {
    history?.request(recent, false, selected);
    // Include a held agent that the operator requested in a later batch.
    // Retry only those agents, never their successfully read neighbours.
    if (history) history.request(history.heldIn(roster));
  }, [history, recent, selected, roster, loadedMobs]);
  const refresh = React.useCallback(() => history?.request(recent, true, selected), [history, recent, selected]);

  const coverage = React.useMemo(() => {
    if (!history || !roster.length) return null;
    const failed: string[] = [];
    const more: string[] = [];
    let read = 0, limited = 0, held = 0, unavailable = 0, pending = 0;
    for (const key of roster) {
      switch (states.get(key)) {
        case "read": read++; break;
        case "limited": read++; limited++; break;
        case "held": held++; break;
        case "unavailable": unavailable++; break;
        case "pending": pending++; break;
        case "failed": failed.push(key); break;
        default: more.push(key);
      }
    }
    const next = more.slice(0, BACKFILL_AGENTS);
    const retry = failed.slice(0, BACKFILL_AGENTS);
    return {
      total: roster.length, read, limited, held, unavailable, pending,
      show: roster.length > BACKFILL_AGENTS || history.showCoverage, remaining: more.length,
      failed: failed.length, next: next.length, retry: retry.length, states,
      loadMore: () => history.request(next),
      retryFailed: () => history.request(retry, true),
    };
  }, [history, roster, states]);
  const loading = Boolean(coverage?.pending);
  const loaded = Boolean(history && (!roster.length || recent.every(key => {
    const state = states.get(key);
    return state && state !== "pending";
  })));
  return { loading, loaded, refresh, coverage };
}

export type HistoryBackfill = ReturnType<typeof useHistoryBackfill>;
