// The activity ledger: what each agent did over the last day, minute by
// minute, its runs as spans, and the messages between each ordered pair of
// agents. Fed with every console frame (before any panel filters them) and
// with history backfills; panels read it through useActivityLedger() for
// sparklines, live state and traffic. Counting reads the shared frame
// classifier, so a frame and its saved history copy count once, and a
// message is one message however many of its ends the console sees: the
// sender's call, its receipt (the envelope id) and the recipient's notice
// (the same id as its delivery id). Ends that no id ties (a call whose
// receipt the console has not seen) pair with the other end on the same
// pair within a minute, one to one.

import React from "react";
import { stripAgentKeyPrefix } from "../../../packages/console-core/src/agent-title";
import { memberReferenceKeys, nestedMobIdsOfMembers } from "../../../packages/console-core/src/member-ref";
import type { ConsoleAgent, ConsoleFrame } from "../types";
import { classifyFrame, type ClassifiedFrame } from "./frame-classifier";

/** The window the ledger keeps. */
export const LEDGER_WINDOW_MS = 24 * 60 * 60 * 1000;
/** One bucket: a minute. */
export const LEDGER_BUCKET_MS = 60_000;
const MAX_BUCKETS = LEDGER_WINDOW_MS / LEDGER_BUCKET_MS;
const MAX_IDENTITIES = 2_000;
const MAX_PAIRS = 2_000;
const MAX_RUNS_PER_IDENTITY = 500;
const MAX_TOOLS_PER_IDENTITY = 1_000;
const MAX_SEEN_EVENTS = 50_000;
const MAX_MESSAGES = 20_000;
const MAX_LIFECYCLE_ENDS = 32;
/** A call and a delivery that no id ties count as one message when this close on one pair. */
const MESSAGE_FALLBACK_MS = 60_000;
const DEFAULT_NOTIFY_MS = 250;

/** What the ledger counts per agent per minute. */
export type LedgerMetric = "turnsStarted" | "turnsFinished" | "failures" | "toolCalls" | "messagesSent" | "events";

export type LedgerCounts = Record<LedgerMetric, number>;

function emptyCounts(): LedgerCounts {
  return { turnsStarted: 0, turnsFinished: 0, failures: 0, toolCalls: 0, messagesSent: 0, events: 0 };
}

/** A run of one agent: from run_started to interaction_complete or
 * interaction_failed. Either end may be unseen (before the window, or still
 * running). */
export interface LedgerRunSpan {
  key: string;
  identity: string;
  runId?: string;
  interactionId?: string;
  startMs?: number;
  endMs?: number;
  outcome?: "ok" | "failed" | "cancelled";
  /** Tool calls the agent made while the run was open. */
  toolCalls: number;
}

/** One tool execution, with its duration when the end reports it. */
export interface LedgerToolSpan {
  key: string;
  identity: string;
  startMs?: number;
  endMs?: number;
  durationMs?: number;
  outcome?: "ok" | "failed" | "cancelled" | "timed_out";
}

/** Messages from one agent to another in a window. */
export interface LedgerTraffic {
  from: string;
  to: string;
  count: number;
  lastMs: number;
}

/** What an agent is doing now, as the ledger saw it. */
export interface LedgerLiveState {
  /** The newest run that started and has not ended. */
  openRun: LedgerRunSpan | null;
  /** A tool execution that started and has not ended. */
  openTool: LedgerToolSpan | null;
  /** A model call that started and has not ended. */
  callingModel: boolean;
  /** The newest frame of the agent the ledger counted. */
  lastActivityMs?: number;
}

/** A window of minute bins ending at `endMs`: `bins` bins of `binMs` each. */
export interface LedgerSeriesWindow {
  bins: number;
  binMs?: number;
  endMs?: number;
}

/** A time window: [sinceMs, untilMs]. */
export interface LedgerWindow {
  sinceMs?: number;
  untilMs?: number;
}

/** Resolves a reference (an identity, member id, label, comms name) to an agent's identity. */
export type LedgerResolver = (reference: string) => string | undefined;

export interface ActivityLedgerReader {
  /** Changes with every change the ledger counts. */
  readonly version: number;
  /** Agents the ledger saw act in its window, newest first. */
  identities(): string[];
  /** Minute counts in bins, oldest bin first. A null identity sums every agent. */
  series(identity: string | null, metric: LedgerMetric, window: LedgerSeriesWindow): number[];
  /** Totals in a window. A null identity sums every agent. */
  totals(identity: string | null, window?: LedgerWindow): LedgerCounts;
  liveState(identity: string): LedgerLiveState;
  /** Whether the agent has a run that started and has not ended. */
  hasOpenRun(identity: string): boolean;
  /** Runs that overlap the window, oldest first. */
  runSpans(identity: string | null, window?: LedgerWindow): LedgerRunSpan[];
  /** Tool executions that overlap the window, oldest first. */
  toolSpans(identity: string | null, window?: LedgerWindow): LedgerToolSpan[];
  /** Messages per ordered pair in the window, busiest first. */
  traffic(window?: LedgerWindow): LedgerTraffic[];
}

export interface ActivityLedger extends ActivityLedgerReader {
  /** Count one frame. Returns whether the ledger changed. */
  ingest(frame: ConsoleFrame): boolean;
  /** Count a page of frames (a history backfill), in any order. */
  ingestMany(frames: readonly ConsoleFrame[]): boolean;
  /** Resolve peer references from now on (and in traffic reads) through `resolver`. */
  setResolver(resolver: LedgerResolver | null): void;
  /** Forget everything. */
  reset(): void;
  /** Listen for changes, at most once per notify interval. */
  subscribe(listener: () => void): () => void;
  getVersion(): number;
  /** Changes when the ledger learns which agent a comms peer id names, or resolves names anew. */
  getPeersVersion(): number;
  /** The comms peer ids the ledger has seen, by the agent each names (agents the resolver knows only). */
  peerIds(): Map<string, string[]>;
}

export interface ActivityLedgerOptions {
  now?: () => number;
  /** How long a burst of changes waits before listeners hear of it (0: at once). */
  notifyMs?: number;
}

function compareAge(a: IdentityRecord, b: IdentityRecord): number {
  return a.lastMs - b.lastMs || a.arrival - b.arrival;
}

interface IdentityRecord {
  identity: string;
  arrival: number;
  heapIndex: number;
  buckets: Map<number, LedgerCounts>;
  // One bounded summary of each kind per busy agent. A change to another
  // agent, a filter, or a new identity alias leaves these counts intact.
  hourly?: { first: number; events: number[]; turnsStarted: number[] };
  total?: { first: number; end: number; counts: LedgerCounts };
  lastMs: number;
  /** Lower bound on the timestamps that can expire at the next sweep. */
  oldestMs: number;
  runs: Map<string, LedgerRunSpan>;
  runByInteraction: Map<string, string>;
  // Undefined means a span changed. Null is a known idle agent.
  openRun?: LedgerRunSpan | null;
  openTool?: LedgerToolSpan | null;
  tools: Map<string, LedgerToolSpan>;
  openModelCalls: Map<string, number>;
  /** Latest model completion per run, including ends received before starts. */
  endedModelCalls: Map<string, number>;
  /** When the agent was retired, respawned, reset or deleted, oldest first. */
  lifecycleEnds: number[];
}

/** One message between agents, as the ledger knows it so far. An end is a
 * console identity (`resolved`) or a peer's reference (a comms name or an
 * opaque peer id) that may resolve later. */
interface MessageRecord {
  atMs: number;
  from: string;
  fromResolved: boolean;
  to: string;
  toResolved: boolean;
  /** Seen from the sender's side: its send call, or its outgoing notice. */
  sent: boolean;
  /** Seen from the recipient's side: its notice, or its ingest. */
  received: boolean;
  /** The sender's side is tied to the envelope by the send's receipt. */
  receipted: boolean;
  /** The send was refused: no message went out. */
  refused: boolean;
}

/** One end of a message a frame shows, keyed so its other ends find it. */
interface MessageFact {
  key: string;
  record: MessageRecord;
}

/** One message with its ends resolved, as the ledger counts it. */
interface CountedMessage {
  from: string;
  to: string;
  atMs: number;
}

/** Counted messages and each agent's sends per minute. */
interface DerivedMessages {
  messages: CountedMessage[];
  sent: Map<string, Map<number, number>>;
}

type Data = Record<string, unknown>;

function recordOf(value: unknown): Data {
  return value && typeof value === "object" && !Array.isArray(value) ? value as Data : {};
}

function textValue(value: unknown): string {
  return typeof value === "string" ? value.trim() : "";
}

function minuteOf(ms: number): number {
  return Math.floor(ms / LEDGER_BUCKET_MS);
}

/** Minute keys in [first, end). A 15-minute chart should not walk a
 * whole day for each agent. For sparse or unbounded reads it is cheaper
 * to visit the recorded minutes, which can arrive out of order. */
function visitMinutes<T>(
  buckets: ReadonlyMap<number, T>, first: number, end: number,
  visit: (value: T, minute: number) => void, bounds?: IdentityRecord,
): void {
  if (!buckets.size || end <= first) return;
  if (bounds && (minuteOf(bounds.lastMs) < first || minuteOf(bounds.oldestMs) >= end)) return;
  if (end - first < buckets.size && Number.isSafeInteger(first) && Number.isSafeInteger(end)) {
    for (let minute = first; minute < end; minute++) {
      const bucket = buckets.get(minute);
      if (bucket !== undefined) visit(bucket, minute);
    }
    return;
  }
  for (const [minute, value] of buckets) {
    if (minute >= first && minute < end) visit(value, minute);
  }
}

function invalidateCounts(record: IdentityRecord): void {
  record.hourly = undefined;
  record.total = undefined;
}

/** The roster and its drawers read both 24-hour series together. Their
 * bins shift by whole minutes, so the first included minute is a complete
 * key even when the clock is partway through a minute. */
function hourlyCounts(record: IdentityRecord, first: number) {
  if (record.hourly?.first === first) return record.hourly;
  const events = new Array<number>(24).fill(0);
  const turnsStarted = new Array<number>(24).fill(0);
  visitMinutes(record.buckets, first, first + MAX_BUCKETS, (counts, minute) => {
    const index = Math.floor((minute - first) / 60);
    events[index] += counts.events;
    turnsStarted[index] += counts.turnsStarted;
  }, record);
  record.hourly = { first, events, turnsStarted };
  return record.hourly;
}

function addCounts(out: LedgerCounts, counts: LedgerCounts): void {
  // Message counts come from resolved pairs, independent of the buckets.
  out.turnsStarted += counts.turnsStarted;
  out.turnsFinished += counts.turnsFinished;
  out.failures += counts.failures;
  out.toolCalls += counts.toolCalls;
  out.events += counts.events;
}

function lastPathSegment(value: string): string {
  return value.split("/").filter(Boolean).pop() || value;
}

const PEER_TOOLS: ReadonlySet<string> = new Set(["send_message", "send_request", "send_response", "reply_to_peer"]);
const LIFECYCLE_ENDS: ReadonlySet<string> = new Set(["identity_retired", "identity_respawned", "identity_reset", "identity_deleted", "member_retired"]);

function compact(lower: string): string {
  return lower.replace(/[^a-z0-9]+/g, "");
}

// Compaction and stripping agent prefixes preserve the last ASCII digit
// and the last character of any nonempty compact alias. Combining them
// keeps groups small with either a shared team number or a shared suffix.
function aliasBucket(key: string): string {
  const last = key.slice(-1);
  if (last >= "0" && last <= "9") return last;
  const suffix = /[a-zA-Z]/.test(last) ? last.toLowerCase() : compact(key.toLowerCase()).slice(-1);
  if (suffix >= "0" && suffix <= "9") return suffix;
  for (let i = key.length - 2; i >= 0; i--) {
    const code = key.charCodeAt(i);
    if (code >= 48 && code <= 57) return key[i]! + suffix;
  }
  return suffix;
}

function createLooseLookup(exact: ReadonlyMap<string, string>): LedgerResolver {
  const buckets = new Map<string, string[] | Map<string, string>>();
  for (const key of exact.keys()) {
    const bucket = aliasBucket(key);
    const keys = buckets.get(bucket);
    if (Array.isArray(keys)) keys.push(key);
    else buckets.set(bucket, [key]);
  }
  return (candidate) => {
    const bucket = aliasBucket(candidate);
    let loose = buckets.get(bucket);
    if (!loose) return undefined;
    if (Array.isArray(loose)) {
      const keys = loose;
      loose = new Map<string, string>();
      buckets.set(bucket, loose);
      for (const key of keys) {
        const identity = exact.get(key)!;
        const lower = key.toLowerCase();
        if (!loose.has(lower)) loose.set(lower, identity);
        const joined = compact(lower);
        if (joined && joined !== lower && !loose.has(joined)) loose.set(joined, identity);
        if (!lower.includes(":")) continue;
        const bare = stripAgentKeyPrefix(lower);
        if (bare !== lower) {
          const alias = compact(bare);
          if (alias && !loose.has(alias)) loose.set(alias, identity);
        }
      }
    }
    const lower = candidate.toLowerCase();
    return loose.get(lower) ?? loose.get(compact(lower)) ?? loose.get(compact(stripAgentKeyPrefix(lower)));
  };
}

/**
 * A resolver for the console's agents: a reference matches an agent's
 * identity, member, agent or session id, durable identity label or display
 * label, exactly or ignoring case and punctuation, whole or by its last path
 * segment ("team/lead/support-member").
 * A reference that starts with a
 * listed nested mob ("alpha/reviewer", "alpha/role/reviewer") names that
 * mob's member, listed or not: never a member of the same name in another
 * mob.
 */
export function createAgentResolver(
  agents: readonly Pick<ConsoleAgent, "identity" | "member_id" | "agent_id" | "session_id" | "label" | "labels" | "mob_id">[],
): LedgerResolver {
  const exact = new Map<string, string>();
  const nested = nestedMobIdsOfMembers(agents);
  const addAlias = (key: unknown, identity: string) => {
    if (typeof key !== "string" || key === identity) return;
    const trimmed = key.trim();
    if (trimmed && !exact.has(trimmed)) exact.set(trimmed, identity);
  };
  for (const agent of agents) {
    const identity = (agent.identity || agent.member_id || agent.agent_id || "").trim();
    if (!identity) continue;
    // The identity often doubles as both IDs. Keep first-match precedence
    // even when an earlier agent already registered this spelling.
    if (!exact.has(identity)) exact.set(identity, identity);
    addAlias(agent.member_id, identity);
    addAlias(agent.agent_id, identity);
    addAlias(agent.session_id, identity);
    addAlias(agent.labels?.agent_identity, identity);
    addAlias(agent.label, identity);
  }
  // Most frames already name an exact roster key. Build the loose aliases
  // only on demand. The exact map preserves the first occurrence of each
  // spelling, in roster order, even if a later refresh changes the agents.
  let loose: LedgerResolver | undefined;
  return (reference) => {
    const trimmed = reference.trim();
    if (!trimmed) return undefined;
    const match = exact.get(trimmed);
    if (match) return match;
    const lookup = memberReferenceKeys(trimmed, nested);
    if (lookup.nested) {
      for (const key of lookup.keys) {
        const found = exact.get(key);
        if (found) return found;
      }
      return lookup.keys[lookup.keys.length - 1];
    }
    loose ??= createLooseLookup(exact);
    const found = loose(trimmed);
    if (found) return found;
    const last = lastPathSegment(trimmed);
    if (last !== trimmed) return exact.get(last) ?? loose(last);
    return undefined;
  };
}

/** The peers a `peers` tool result lists: peer id to name. */
function peersFromResult(data: Data): Array<[string, string]> {
  const candidates: unknown[] = [data.result, data.content];
  const out: Array<[string, string]> = [];
  for (const candidate of candidates) {
    const texts = Array.isArray(candidate)
      ? candidate.map((block) => textValue(recordOf(block).text))
      : [typeof candidate === "string" ? candidate : candidate && typeof candidate === "object" ? JSON.stringify(candidate) : ""];
    for (const text of texts) {
      if (!text) continue;
      try {
        const parsed = recordOf(JSON.parse(text));
        for (const peer of Array.isArray(parsed.peers) ? parsed.peers : []) {
          const record = recordOf(peer);
          const id = textValue(record.peer_id);
          const name = textValue(record.name) || textValue(record.display_name);
          if (id && name) out.push([id, name]);
        }
      } catch {
        // Not a JSON peers list.
      }
    }
  }
  return out;
}

/** Whether a comms block (or an ingest) is a message between agents, not lifecycle news or progress. */
function isMessageComms(record: Data): boolean {
  const kind = textValue(record.kind);
  if (kind === "lifecycle" || kind === "response_progress") return false;
  return !/^mob\.kickoff_/.test(textValue(record.intent));
}

/** Whether a send tool's result refused the send ({"error": ...}, or is_error). */
function sendRefused(data: Data): boolean {
  if (data.is_error === true) return true;
  for (const candidate of [data.result, data.content]) {
    if (candidate && typeof candidate === "object" && !Array.isArray(candidate)) {
      if (textValue(recordOf(candidate).error)) return true;
      continue;
    }
    const texts = Array.isArray(candidate)
      ? candidate.map((block) => textValue(recordOf(block).text))
      : [typeof candidate === "string" ? candidate : ""];
    for (const text of texts) {
      if (!text.includes("\"error\"")) continue;
      try {
        if (textValue(recordOf(JSON.parse(text)).error)) return true;
      } catch {
        // Not a JSON result.
      }
    }
  }
  return false;
}

/** The envelope id a send tool's receipt names: the id the recipient's notice carries as its delivery id. */
function sentEnvelopeId(data: Data): string {
  for (const candidate of [data.result, data.content]) {
    const texts = Array.isArray(candidate)
      ? candidate.map((block) => textValue(recordOf(block).text))
      : [typeof candidate === "string" ? candidate : candidate && typeof candidate === "object" ? JSON.stringify(candidate) : ""];
    for (const text of texts) {
      if (!text || !text.includes("envelope_id")) continue;
      try {
        const parsed = recordOf(JSON.parse(text));
        const id = textValue(recordOf(parsed.receipt).envelope_id) || textValue(parsed.envelope_id);
        if (id) return id;
      } catch {
        // Not a JSON receipt.
      }
    }
  }
  return "";
}

/** The comms blocks of a notice frame (or of a saved message carrying one). */
function commsBlocksOf(data: Data): Data[] {
  const blocks: Data[] = [];
  for (const candidate of [data, recordOf(data.message)]) {
    if (textValue(candidate.type) === "comms") blocks.push(candidate);
    for (const block of Array.isArray(candidate.blocks) ? candidate.blocks : []) {
      const record = recordOf(block);
      if (textValue(record.type) === "comms") blocks.push(record);
    }
  }
  return blocks;
}

type TimedSpan = LedgerRunSpan | LedgerToolSpan;

function spanStart(span: TimedSpan): number {
  return span.startMs ?? span.endMs ?? 0;
}

/** Today reads the colony in time order on every live update. Keep one
 * chronological index of the ledger's own spans, never of the returned
 * copies. Most updates change only an outcome or append at the live end. */
class SpanOrder<T extends TimedSpan> {
  private ordered?: T[];

  clear(): void {
    this.ordered = undefined;
  }

  update(span: T, previous: number | undefined): void {
    if (!this.ordered || previous === spanStart(span)) return;
    const tail = this.ordered.at(-1);
    // Ties belong in record order, even when frames arrive out of order.
    if (previous === undefined && (!tail || spanStart(span) > spanStart(tail))) {
      this.ordered.push(span);
    } else {
      this.clear();
    }
  }

  all(records: Iterable<IdentityRecord>, spansOf: (record: IdentityRecord) => Iterable<T>): T[] {
    if (!this.ordered) {
      const spans: T[] = [];
      for (const record of records) for (const span of spansOf(record)) spans.push(span);
      this.ordered = spans.sort((a, b) => spanStart(a) - spanStart(b));
    }
    return this.ordered;
  }
}

function newestOpen<T extends TimedSpan>(spans: Map<string, T>): T | null {
  let latest: T | null = null;
  for (const span of spans.values()) {
    if (span.endMs !== undefined || span.startMs === undefined) continue;
    if (!latest || span.startMs > latest.startMs!) latest = span;
  }
  return latest;
}

class Ledger implements ActivityLedger {
  version = 0;
  private readonly runOrder = new SpanOrder<LedgerRunSpan>();
  private readonly toolOrder = new SpanOrder<LedgerToolSpan>();
  private identityRecords = new Map<string, IdentityRecord>();
  // Only build the min-heap once the cap actually causes an eviction.
  private evictionHeap: IdentityRecord[] | null = null;
  private nextArrival = 0;
  // Lookup occurs for each live mark, chart row and agent card. Keep an
  // index of references, so changes inside a record need no invalidation.
  private recordsByName: Map<string, IdentityRecord[]> | null = null;
  /** Messages by key, and the keys of their other ends. */
  private messages = new Map<string, MessageRecord>();
  private oldestMessageMs = Infinity;
  private messageAliases = new Map<string, string>();
  private derived: DerivedMessages | null = null;
  /** What send calls' results said, kept for a call that lands later: tied to its envelope, or refused. */
  private callResults = new Map<string, "receipted" | "refused">();
  /** Peer ids to the names (or identities) they stand for. */
  private peerNames = new Map<string, string>();
  private peersVersion = 0;
  private seen = new Set<string>();
  private seenOrder: string[] = [];
  private seenIndex = 0;
  private resolver: LedgerResolver | null = null;
  private listeners = new Set<() => void>();
  private notifyTimer: ReturnType<typeof setTimeout> | null = null;
  /** The version listeners last heard of: what getVersion answers, so a
   * reader re-renders once per notification, not once per frame. */
  private publishedVersion = 0;
  private ingestsSincePrune = 0;
  private readonly now: () => number;
  private readonly notifyMs: number;

  constructor(options: ActivityLedgerOptions = {}) {
    this.now = options.now ?? Date.now;
    this.notifyMs = Math.max(0, options.notifyMs ?? DEFAULT_NOTIFY_MS);
  }

  getVersion = (): number => this.publishedVersion;

  getPeersVersion = (): number => this.peersVersion;

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  setResolver(resolver: LedgerResolver | null): void {
    this.resolver = resolver;
    this.derived = null;
    this.recordsByName = null;
    // Keep the first notification deadline for activity arriving during
    // roster setup. Without data the version stays unchanged, so publish()
    // cannot interrupt a transcript expansion just to resolve no names.
    if (!this.identityRecords.size && !this.messages.size && !this.peerNames.size) {
      this.schedulePublish();
      return;
    }
    this.peersVersion += 1;
    this.changed();
  }

  reset(): void {
    this.identityRecords.clear();
    this.evictionHeap = null;
    this.nextArrival = 0;
    this.runOrder.clear();
    this.toolOrder.clear();
    this.recordsByName = null;
    this.messages.clear();
    this.oldestMessageMs = Infinity;
    this.derived = null;
    this.messageAliases.clear();
    this.callResults.clear();
    this.peerNames.clear();
    this.peersVersion += 1;
    this.seen.clear();
    this.seenOrder.length = 0;
    this.seenIndex = 0;
    this.changed();
  }

  ingestMany(frames: readonly ConsoleFrame[]): boolean {
    let changed = false;
    for (const frame of frames) changed = this.ingestOne(frame) || changed;
    if (changed) this.changed();
    return changed;
  }

  ingest(frame: ConsoleFrame): boolean {
    const changed = this.ingestOne(frame);
    if (changed) this.changed();
    return changed;
  }

  private ingestOne(frame: ConsoleFrame): boolean {
    const data = recordOf(frame.data);
    // What a peer id stands for holds however old the frame that says so.
    let changed = this.capturePeers(frame, data);
    const atMs = frame.timestampMs;
    if (typeof atMs !== "number" || !Number.isFinite(atMs)) return changed;
    const nowMs = this.now();
    if (atMs < nowMs - LEDGER_WINDOW_MS) return changed;
    if (++this.ingestsSincePrune >= 500) {
      this.ingestsSincePrune = 0;
      this.prune(nowMs);
    }
    const classified = classifyFrame(frame);
    const identity = this.canonical(frame.identity);
    changed = this.applySpan(classified, identity, atMs, frame.event) || changed;
    // Messages merge by their own keys, whichever copy of a frame shows them.
    if (this.applyMessages(frame, data, identity, atMs)) {
      this.derived = null;
      changed = true;
    }
    if (this.seen.has(classified.eventKey)) return changed;
    this.remember(classified.eventKey);
    if (identity) changed = this.count(identity, classified, frame, atMs) || changed;
    return changed;
  }

  private remember(key: string): void {
    // A new Set iterator has to skip every previously deleted slot.
    // Keep insertion order in a ring so eviction stays O(1) past 50k.
    const oldest = this.seenOrder[this.seenIndex];
    if (oldest !== undefined) this.seen.delete(oldest);
    this.seen.add(key);
    this.seenOrder[this.seenIndex] = key;
    this.seenIndex = (this.seenIndex + 1) % MAX_SEEN_EVENTS;
  }

  private canonical(reference: string | undefined | null): string {
    const trimmed = (reference || "").trim();
    if (!trimmed || trimmed === "_system") return "";
    return this.resolver?.(trimmed) ?? trimmed;
  }

  /** A peer reference as an agent's identity: the peers registry's name for
   * an opaque peer id, then the resolver, else the reference's last segment. */
  private peerIdentity(reference: string): string {
    const trimmed = reference.trim();
    if (!trimmed) return "";
    const named = this.peerNames.get(trimmed) ?? trimmed;
    return this.resolver?.(named) ?? this.resolver?.(lastPathSegment(named)) ?? lastPathSegment(named);
  }

  private record(identity: string, atMs: number): IdentityRecord {
    let record = this.identityRecords.get(identity);
    if (!record) {
      record = {
        identity, arrival: this.nextArrival++, heapIndex: -1,
        buckets: new Map(), lastMs: atMs, oldestMs: atMs, runs: new Map(), runByInteraction: new Map(), tools: new Map(),
        openModelCalls: new Map(), endedModelCalls: new Map(), lifecycleEnds: [],
      };
      if (this.identityRecords.size >= MAX_IDENTITIES) this.evictOldestIdentity(record);
      this.identityRecords.set(identity, record);
      this.recordsByName = null;
    }
    if (atMs > record.lastMs) {
      record.lastMs = atMs;
      if (this.evictionHeap) this.siftDown(this.evictionHeap, record.heapIndex);
    }
    if (atMs < record.oldestMs) record.oldestMs = atMs;
    return record;
  }

  private evictOldestIdentity(incoming: IdentityRecord): void {
    if (!this.evictionHeap) {
      this.evictionHeap = [...this.identityRecords.values()].sort(compareAge);
      this.evictionHeap.forEach((record, index) => { record.heapIndex = index; });
    }
    // Evict before admitting even an older backfill. Equal times evict
    // in original Map insertion order, including after activity updates.
    const heap = this.evictionHeap;
    this.identityRecords.delete(heap[0]!.identity);
    heap[0] = incoming;
    this.siftDown(heap, 0);
    this.runOrder.clear();
    this.toolOrder.clear();
  }

  // New records replace the root. Existing timestamps can only increase.
  private siftDown(heap: IdentityRecord[], index: number): void {
    const record = heap[index]!;
    while (2 * index + 1 < heap.length) {
      let child = 2 * index + 1;
      if (child + 1 < heap.length && compareAge(heap[child + 1]!, heap[child]!) < 0) child++;
      if (compareAge(record, heap[child]!) <= 0) break;
      heap[index] = heap[child]!;
      heap[index]!.heapIndex = index;
      index = child;
    }
    heap[index] = record;
    record.heapIndex = index;
  }

  /** Learn peer ids' names: from the `peers` tool's results, and from every
   * comms notice, which names its peer by id and comms name. */
  private capturePeers(frame: ConsoleFrame, data: Data): boolean {
    const learned: Array<[string, string]> = [];
    if (frame.event === "tool_execution_completed" || frame.event === "tool_result_received") {
      if ((textValue(data.name) || textValue(data.tool_name)) === "peers") learned.push(...peersFromResult(data));
    } else if (frame.event === "peer_content_ingested") {
      const peer = recordOf(data.peer);
      const id = textValue(peer.id);
      const name = textValue(peer.display_name);
      if (id && name) learned.push([id, name]);
    } else if (frame.event === "system_notice") {
      for (const block of commsBlocksOf(data)) {
        const peer = recordOf(block.peer);
        const id = textValue(peer.id);
        const name = textValue(peer.display_name);
        if (id && name) learned.push([id, name]);
        // A peer added to the agent's comms names its id in the spec.
        const payload = recordOf(block.payload);
        const spec = recordOf(payload.peer_spec);
        const specId = textValue(spec.peer_id);
        const specName = textValue(spec.name) || textValue(payload.peer);
        if (specId && specName) learned.push([specId, specName]);
      }
    }
    let changed = false;
    for (const [id, name] of learned) changed = this.learnPeer(id, name) || changed;
    return changed;
  }

  /** Remember what a peer reference stands for: a name, or an agent's identity. */
  private learnPeer(reference: string, name: string): boolean {
    if (this.peerNames.get(reference) === name) return false;
    this.peerNames.set(reference, name);
    this.derived = null;
    this.peersVersion += 1;
    return true;
  }

  private count(identity: string, classified: ClassifiedFrame, frame: ConsoleFrame, atMs: number): boolean {
    const record = this.record(identity, atMs);
    const minute = minuteOf(atMs);
    let counts = record.buckets.get(minute);
    if (!counts) {
      counts = emptyCounts();
      record.buckets.set(minute, counts);
      if (record.buckets.size > MAX_BUCKETS) {
        record.buckets.delete(Math.min(...record.buckets.keys()));
        invalidateCounts(record);
      }
    }
    let changed = false;
    const bump = (metric: LedgerMetric) => { counts![metric] += 1; changed = true; };
    if (!classified.internal) bump("events");
    if (classified.span?.kind === "run" && classified.span.edge === "start") bump("turnsStarted");
    if (classified.span?.kind === "run" && classified.span.edge === "end" && classified.span.outcome === "ok") bump("turnsFinished");
    if (classified.severity === "crit") bump("failures");
    if (frame.event === "tool_call_requested" || frame.event === "tool_call") {
      bump("toolCalls");
      const open = this.newestOpenRun(record);
      if (open) open.toolCalls += 1;
    }
    if (changed) invalidateCounts(record);
    return changed;
  }

  private newestOpenRun(record: IdentityRecord): LedgerRunSpan | null {
    if (record.openRun === undefined) record.openRun = newestOpen(record.runs);
    return record.openRun;
  }

  private applySpan(classified: ClassifiedFrame, identity: string, atMs: number, event: string): boolean {
    if (!identity) return false;
    if (LIFECYCLE_ENDS.has(event)) {
      // A retire, respawn, reset or delete ends the runs, tools and calls that
      // started before it and are still open. What started after it belongs
      // to what came next: history can land after live frames, so an old
      // lifecycle change never ends a live run.
      const record = this.record(identity, atMs);
      let changed = false;
      if (!record.lifecycleEnds.includes(atMs)) {
        record.lifecycleEnds.push(atMs);
        record.lifecycleEnds.sort((a, b) => a - b);
        if (record.lifecycleEnds.length > MAX_LIFECYCLE_ENDS) record.lifecycleEnds.shift();
        changed = true;
      }
      for (const run of record.runs.values()) {
        if (run.endMs !== undefined || run.startMs === undefined || run.startMs >= atMs) continue;
        run.endMs = atMs;
        run.outcome = "cancelled";
        record.openRun = undefined;
        changed = true;
      }
      for (const tool of record.tools.values()) {
        if (tool.endMs !== undefined || tool.startMs === undefined || tool.startMs >= atMs) continue;
        tool.endMs = atMs;
        tool.outcome = "cancelled";
        record.openTool = undefined;
        changed = true;
      }
      for (const [key, startMs] of record.openModelCalls) {
        if (startMs >= atMs) continue;
        record.openModelCalls.delete(key);
        changed = true;
      }
      return changed;
    }
    const span = classified.span;
    if (!span) return false;
    const record = this.record(identity, atMs);
    if (span.kind === "run") {
      let key = span.runId ? `run:${identity}:${span.runId}` : span.key;
      if (!span.runId && span.interactionId) key = record.runByInteraction.get(span.interactionId) ?? key;
      let run = record.runs.get(key);
      const previous = run && spanStart(run);
      if (!run) {
        run = { key, identity, toolCalls: 0 };
        record.runs.set(key, run);
      }
      if (span.runId) run.runId = span.runId;
      if (span.interactionId) {
        run.interactionId = span.interactionId;
        record.runByInteraction.set(span.interactionId, key);
      }
      if (span.edge === "start") {
        if (run.startMs === atMs) return false;
        run.startMs = run.startMs === undefined ? atMs : Math.min(run.startMs, atMs);
        // A lifecycle change the ledger already saw after this start ended it.
        const ended = run.endMs === undefined ? this.lifecycleEndAfter(record, run.startMs) : undefined;
        if (ended !== undefined) {
          run.endMs = ended;
          run.outcome = "cancelled";
        }
      } else {
        const outcome: LedgerRunSpan["outcome"] = span.outcome === "timed_out" ? "failed" : span.outcome ?? "ok";
        if (run.endMs === atMs && run.outcome === outcome) return false;
        run.endMs = atMs;
        run.outcome = outcome;
        this.endModelCall(record, run.runId ?? run.interactionId ?? "", atMs);
        if (run.runId && run.interactionId) this.endModelCall(record, run.interactionId, atMs);
      }
      this.runOrder.update(run, previous);
      record.openRun = undefined;
      // A new span has no timestamp until the edge above is applied.
      // Evicting earlier would always discard the new run as the oldest.
      if (record.runs.size > MAX_RUNS_PER_IDENTITY) this.dropRun(record, this.oldestSpan(record.runs));
      return true;
    }
    if (span.kind === "tool") {
      let tool = record.tools.get(span.key);
      const previous = tool && spanStart(tool);
      if (!tool) {
        tool = { key: span.key, identity };
        record.tools.set(span.key, tool);
      }
      const before = `${tool.startMs}:${tool.endMs}:${tool.outcome}:${tool.durationMs}`;
      if (span.edge === "start") {
        tool.startMs = tool.startMs === undefined ? atMs : Math.min(tool.startMs, atMs);
        const ended = tool.endMs === undefined ? this.lifecycleEndAfter(record, tool.startMs) : undefined;
        if (ended !== undefined) {
          tool.endMs = ended;
          tool.outcome = "cancelled";
        }
      } else {
        tool.endMs = atMs;
        tool.outcome = span.outcome;
        if (classified.durationMs !== undefined) {
          tool.durationMs = classified.durationMs;
          tool.startMs ??= atMs - classified.durationMs;
        }
      }
      this.toolOrder.update(tool, previous);
      record.openTool = undefined;
      if (record.tools.size > MAX_TOOLS_PER_IDENTITY) this.dropTool(record, this.oldestSpan(record.tools));
      return before !== `${tool.startMs}:${tool.endMs}:${tool.outcome}:${tool.durationMs}`;
    }
    // A late history frame can precede a completed call, a later turn
    // of the same run or a reset. Keep the newest live call in each run.
    const call = span.runId ?? "";
    if (span.edge === "start") {
      if ((record.openModelCalls.get(call) ?? -Infinity) >= atMs
        || (record.endedModelCalls.get(call) ?? -Infinity) >= atMs
        || this.lifecycleEndAfter(record, atMs) !== undefined) return false;
      record.openModelCalls.set(call, atMs);
      return true;
    }
    return this.endModelCall(record, call, atMs);
  }

  private endModelCall(record: IdentityRecord, call: string, atMs: number): boolean {
    const started = record.openModelCalls.get(call);
    if ((started !== undefined && started > atMs) || (record.endedModelCalls.get(call) ?? -Infinity) >= atMs) return false;
    record.endedModelCalls.delete(call);
    record.endedModelCalls.set(call, atMs);
    // A run can be named by both its run ID and its interaction ID.
    if (record.endedModelCalls.size > 2 * MAX_RUNS_PER_IDENTITY) {
      record.endedModelCalls.delete(record.endedModelCalls.keys().next().value!);
    }
    return record.openModelCalls.delete(call);
  }

  /** The first retire, respawn, reset or delete of the agent after `startMs`. */
  private lifecycleEndAfter(record: IdentityRecord, startMs: number): number | undefined {
    return record.lifecycleEnds.find((endMs) => endMs > startMs);
  }

  /** Each edge can exceed the limit by one. Select one victim in a
   * single pass, preferring closed work to an older, still-live span. */
  private oldestSpan<T extends TimedSpan>(spans: Map<string, T>): T {
    let ended: T | undefined;
    let open: T | undefined;
    for (const span of spans.values()) {
      if (span.endMs !== undefined) {
        if (!ended || span.endMs < ended.endMs!) ended = span;
      } else if (!open || span.startMs! < open.startMs!) {
        open = span;
      }
    }
    return ended ?? open!;
  }

  private dropRun(record: IdentityRecord, run: LedgerRunSpan): void {
    record.runs.delete(run.key);
    // Capacity eviction can leave older aliases for this run to clear.
    record.oldestMs = -Infinity;
    this.runOrder.clear();
    record.openRun = undefined;
    if (run.interactionId && record.runByInteraction.get(run.interactionId) === run.key) {
      record.runByInteraction.delete(run.interactionId);
      record.openModelCalls.delete(run.interactionId);
    }
    if (run.runId) record.openModelCalls.delete(run.runId);
  }

  private dropTool(record: IdentityRecord, tool: LedgerToolSpan): void {
    record.tools.delete(tool.key);
    this.toolOrder.clear();
    record.openTool = undefined;
  }

  /** The ends of messages this frame shows: a send call, a send's receipt
   * (which ties the call to its envelope id, or says the send was refused),
   * a comms notice, or a peer content ingest. */
  private applyMessages(frame: ConsoleFrame, data: Data, identity: string, atMs: number): boolean {
    if (!identity) return false;
    const name = textValue(data.name) || textValue(data.tool_name);
    const callId = textValue(data.id) || textValue(data.tool_call_id);
    if (frame.event === "tool_call_requested" || frame.event === "tool_call") {
      if (!PEER_TOOLS.has(name)) return false;
      const args = recordOf(data.args);
      const to = textValue(args.display_name) || textValue(args.to) || textValue(args.identity)
        || textValue(args.target_identity) || textValue(args.recipient) || textValue(args.peer_id);
      if (!to) return false;
      const key = `call:${identity}:${callId || frame.id}`;
      return this.recordMessage({
        key,
        record: {
          atMs, from: identity, fromResolved: true, to, toResolved: false,
          sent: true, received: false, receipted: false, refused: false,
        },
      });
    }
    if ((frame.event === "tool_result_received" || frame.event === "tool_execution_completed") && callId) {
      // A saved copy of the result may name no tool: its receipt still says what it is.
      const callKey = `call:${identity}:${callId}`;
      const envelope = sentEnvelopeId(data);
      const result = envelope ? "receipted" : sendRefused(data) ? "refused" : null;
      if (!result) return false;
      if (!this.callResults.has(callKey)) {
        this.callResults.set(callKey, result);
        if (this.callResults.size > MAX_MESSAGES) this.callResults.delete(this.callResults.keys().next().value!);
      }
      let changed = envelope ? this.linkMessages(callKey, `envelope:${envelope}`) : false;
      const call = this.messages.get(this.messageKey(callKey));
      if (call && !call[result]) {
        call[result] = true;
        changed = true;
      }
      return changed;
    }
    if (frame.event === "peer_content_ingested") {
      // The recipient's live record of an incoming message: its delivery id is the envelope id.
      const peer = recordOf(data.peer);
      const other = textValue(peer.display_name) || textValue(peer.id);
      const delivery = textValue(data.delivery_id);
      if (!other || !delivery || !isMessageComms(data)) return false;
      return this.recordMessage({
        key: `envelope:${delivery}`,
        record: {
          atMs, from: other, fromResolved: false, to: identity, toResolved: true,
          sent: false, received: true, receipted: false, refused: false,
        },
      });
    }
    if (frame.event !== "system_notice") return false;
    let changed = false;
    commsBlocksOf(data).forEach((block, index) => {
      if (!isMessageComms(block)) return;
      const peer = recordOf(block.peer);
      const other = textValue(peer.display_name) || textValue(peer.id);
      if (!other) return;
      const outgoing = textValue(block.direction) === "outgoing";
      // An incoming notice's delivery id is the sender's envelope id.
      const delivery = textValue(block.delivery_id);
      const key = delivery && !outgoing
        ? `envelope:${delivery}`
        : `notice:${identity}:${outgoing ? "out" : "in"}:${delivery || textValue(block.request_id) || frame.id}:${index}`;
      changed = this.recordMessage({
        key,
        record: outgoing
          ? { atMs, from: identity, fromResolved: true, to: other, toResolved: false, sent: true, received: false, receipted: false, refused: false }
          : { atMs, from: other, fromResolved: false, to: identity, toResolved: true, sent: false, received: true, receipted: false, refused: false },
      }) || changed;
    });
    return changed;
  }

  private messageKey(key: string): string {
    let current = key;
    for (let hops = 0; hops < 8; hops++) {
      const next = this.messageAliases.get(current);
      if (!next || next === current) break;
      current = next;
    }
    return current;
  }

  private recordMessage(fact: MessageFact): boolean {
    const key = this.messageKey(fact.key);
    const record = { ...fact.record };
    this.oldestMessageMs = Math.min(this.oldestMessageMs, record.atMs);
    // A send's result may land before the call it answers.
    const result = this.callResults.get(key);
    if (result) record[result] = true;
    const known = this.messages.get(key);
    if (known) return this.mergeMessage(known, record);
    this.messages.set(key, record);
    if (this.messages.size > MAX_MESSAGES) this.messages.delete(this.messages.keys().next().value!);
    return true;
  }

  /** Two keys name one message (a call and its receipt's envelope): one record, its ends merged. */
  private linkMessages(a: string, b: string): boolean {
    const first = this.messageKey(a);
    const second = this.messageKey(b);
    if (first === second) return false;
    const kept = this.messages.get(first);
    const merged = this.messages.get(second);
    this.messageAliases.set(second, first);
    if (this.messageAliases.size > MAX_MESSAGES * 2) this.messageAliases.delete(this.messageAliases.keys().next().value!);
    if (!merged) return false;
    this.messages.delete(second);
    if (!kept) {
      this.messages.set(first, merged);
      return true;
    }
    this.mergeMessage(kept, merged);
    return true;
  }

  /** Keep the known ends: a console identity over a peer reference. When a
   * peer id meets the identity it stands for, remember it. */
  private mergeMessage(kept: MessageRecord, other: MessageRecord): boolean {
    let changed = false;
    if (!kept.toResolved && other.toResolved) {
      if (kept.to !== other.to) this.learnPeer(kept.to, other.to);
      kept.to = other.to;
      kept.toResolved = true;
      changed = true;
    }
    if (!kept.fromResolved && other.fromResolved) {
      if (kept.from !== other.from) this.learnPeer(kept.from, other.from);
      kept.from = other.from;
      kept.fromResolved = true;
      changed = true;
    }
    if (other.atMs < kept.atMs) {
      kept.atMs = other.atMs;
      changed = true;
    }
    for (const flag of ["sent", "received", "receipted", "refused"] as const) {
      if (other[flag] && !kept[flag]) {
        kept[flag] = true;
        changed = true;
      }
    }
    return changed;
  }

  /** A message end as an agent's identity: a console identity through the resolver; a peer reference through its name first. */
  private messageEnd(reference: string, resolved: boolean): string {
    return resolved ? this.canonical(reference) || reference : this.peerIdentity(reference);
  }

  /** Count messages again only when a message or the identity of one of
   * its ends changes. Normal activity and tokens can outnumber handoffs
   * by orders of magnitude. A send call no receipt tied to its envelope
   * and a delivery no send was tied to are one message when they share a
   * pair and lie within a minute, paired one to one in time order. */
  private derivedMessages(): DerivedMessages {
    if (this.derived) return this.derived;
    const messages: CountedMessage[] = [];
    const loose = new Map<string, { calls: CountedMessage[]; deliveries: CountedMessage[] }>();
    for (const message of this.messages.values()) {
      if (message.refused) continue;
      const from = this.messageEnd(message.from, message.fromResolved);
      const to = this.messageEnd(message.to, message.toResolved);
      if (!from || !to || from === to) continue;
      const counted = { from, to, atMs: message.atMs };
      // A receipted end is tied by id: it waits for its other end, never pairs by time.
      const call = message.sent && !message.received && !message.receipted;
      const delivery = message.received && !message.sent && !message.receipted;
      if (!call && !delivery) {
        messages.push(counted);
        continue;
      }
      const key = `${from}\u0000${to}`;
      let ends = loose.get(key);
      if (!ends) {
        ends = { calls: [], deliveries: [] };
        loose.set(key, ends);
      }
      (call ? ends.calls : ends.deliveries).push(counted);
    }
    for (const { calls, deliveries } of loose.values()) {
      calls.sort((a, b) => a.atMs - b.atMs);
      deliveries.sort((a, b) => a.atMs - b.atMs);
      let i = 0;
      let j = 0;
      while (i < calls.length && j < deliveries.length) {
        const call = calls[i]!;
        const delivery = deliveries[j]!;
        if (delivery.atMs < call.atMs - MESSAGE_FALLBACK_MS) {
          messages.push(delivery);
          j += 1;
        } else if (delivery.atMs > call.atMs + MESSAGE_FALLBACK_MS) {
          messages.push(call);
          i += 1;
        } else {
          messages.push({ ...call, atMs: Math.min(call.atMs, delivery.atMs) });
          i += 1;
          j += 1;
        }
      }
      messages.push(...calls.slice(i), ...deliveries.slice(j));
    }
    const sent = new Map<string, Map<number, number>>();
    for (const message of messages) {
      const minute = minuteOf(message.atMs);
      let byMinute = sent.get(message.from);
      if (!byMinute) {
        byMinute = new Map();
        sent.set(message.from, byMinute);
      }
      byMinute.set(minute, (byMinute.get(minute) ?? 0) + 1);
    }
    this.derived = { messages, sent };
    return this.derived;
  }

  private prune(nowMs: number): void {
    const cutoff = nowMs - LEDGER_WINDOW_MS;
    const oldestMinute = minuteOf(cutoff);
    for (const [identity, record] of this.identityRecords) {
      // A history page can trigger several sweeps. Skip agents whose
      // entire history is still in the window, including late arrivals.
      if (record.oldestMs >= cutoff) continue;
      let next = Infinity;
      const expired = (atMs: number) => {
        if (atMs < cutoff) return true;
        next = Math.min(next, atMs);
        return false;
      };
      for (const minute of record.buckets.keys()) {
        if (minute < oldestMinute) {
          record.buckets.delete(minute);
          invalidateCounts(record);
        } else next = Math.min(next, (minute + 1) * LEDGER_BUCKET_MS - 1);
      }
      for (const run of record.runs.values()) {
        if (expired(run.endMs ?? run.startMs ?? 0)) this.dropRun(record, run);
      }
      for (const [interaction, key] of record.runByInteraction) {
        if (!record.runs.has(key)) record.runByInteraction.delete(interaction);
      }
      for (const [key, startMs] of record.openModelCalls) {
        if (expired(startMs)) record.openModelCalls.delete(key);
      }
      for (const [key, endMs] of record.endedModelCalls) {
        if (expired(endMs)) record.endedModelCalls.delete(key);
      }
      for (const tool of record.tools.values()) {
        if (expired(tool.endMs ?? tool.startMs ?? 0)) this.dropTool(record, tool);
      }
      if (record.buckets.size === 0 && record.runs.size === 0 && expired(record.lastMs)) {
        this.identityRecords.delete(identity);
        this.evictionHeap = null;
        this.recordsByName = null;
      }
      record.oldestMs = next;
    }
    if (this.oldestMessageMs >= cutoff) return;
    this.oldestMessageMs = Infinity;
    for (const [key, message] of this.messages) {
      if (message.atMs < cutoff) {
        this.messages.delete(key);
        this.derived = null;
      } else {
        this.oldestMessageMs = Math.min(this.oldestMessageMs, message.atMs);
      }
    }
  }

  private changed(): void {
    this.version += 1;
    this.schedulePublish();
  }

  private schedulePublish(): void {
    if (this.listeners.size === 0 || this.notifyMs === 0) {
      this.publish();
      return;
    }
    if (this.notifyTimer !== null) return;
    this.notifyTimer = setTimeout(() => {
      this.notifyTimer = null;
      this.publish();
    }, this.notifyMs);
  }

  private publish(): void {
    if (this.publishedVersion === this.version) return;
    this.publishedVersion = this.version;
    for (const listener of [...this.listeners]) listener();
  }

  // ── Reads ──────────────────────────────────────────────────────────

  peerIds(): Map<string, string[]> {
    const out = new Map<string, string[]>();
    for (const [reference, name] of this.peerNames) {
      const identity = this.resolver?.(name) ?? this.resolver?.(lastPathSegment(name));
      if (!identity || identity === reference) continue;
      const ids = out.get(identity);
      if (ids) ids.push(reference);
      else out.set(identity, [reference]);
    }
    return out;
  }

  identities(): string[] {
    const ordered = [...this.identityRecords.entries()]
      .sort(([, a], [, b]) => b.lastMs - a.lastMs)
      .map(([identity]) => this.canonical(identity) || identity);
    return [...new Set(ordered)];
  }

  /** The records an identity's reads cover: its own, and any kept under another name that now resolves to it. */
  private recordsFor(identity: string | null): IdentityRecord[] {
    if (identity === null) return [...this.identityRecords.values()];
    if (!this.recordsByName) {
      const index = new Map<string, IdentityRecord[]>();
      const add = (name: string, record: IdentityRecord) => {
        const group = index.get(name);
        if (group) group.push(record);
        else index.set(name, [record]);
      };
      for (const [key, record] of this.identityRecords) {
        add(key, record);
        const resolved = this.canonical(key);
        if (resolved && resolved !== key) add(resolved, record);
      }
      this.recordsByName = index;
    }
    return this.recordsByName.get(this.canonical(identity) || identity) ?? [];
  }

  series(identity: string | null, metric: LedgerMetric, window: LedgerSeriesWindow): number[] {
    const bins = Math.max(0, Math.floor(window.bins));
    const binMs = Math.max(LEDGER_BUCKET_MS, window.binMs ?? LEDGER_BUCKET_MS);
    const endMs = window.endMs ?? this.now();
    const out = new Array<number>(bins).fill(0);
    if (bins === 0) return out;
    const startMs = endMs - bins * binMs;
    // Series place each minute by its starting timestamp, exclusive of
    // the right edge. A partial first minute belongs to the previous bin.
    const first = Math.ceil(startMs / LEDGER_BUCKET_MS);
    const end = Math.ceil(endMs / LEDGER_BUCKET_MS);
    const add = (n: number, minute: number) => {
      const atMs = minute * LEDGER_BUCKET_MS;
      out[Math.min(bins - 1, Math.floor((atMs - startMs) / binMs))] += n;
    };
    if (metric === "messagesSent") {
      for (const byMinute of this.sentFor(identity)) visitMinutes(byMinute, first, end, add);
    } else {
      const count = (counts: LedgerCounts, minute: number) => add(counts[metric], minute);
      const hourly = bins === 24 && binMs === 60 * LEDGER_BUCKET_MS;
      for (const record of this.recordsFor(identity)) {
        if (hourly && record.buckets.size >= 60 && (metric === "events" || metric === "turnsStarted")) {
          const values = hourlyCounts(record, first)[metric];
          for (let i = 0; i < bins; i++) out[i] += values[i];
        } else {
          visitMinutes(record.buckets, first, end, count, record);
        }
      }
    }
    return out;
  }

  /** The per-minute counts of messages the agent sent (every agent's for null). */
  private sentFor(identity: string | null): Array<Map<number, number>> {
    const { sent } = this.derivedMessages();
    if (identity === null) return [...sent.values()];
    const canonical = this.canonical(identity) || identity;
    const byMinute = sent.get(canonical);
    return byMinute ? [byMinute] : [];
  }

  totals(identity: string | null, window: LedgerWindow = {}): LedgerCounts {
    const sinceMs = window.sinceMs ?? Number.NEGATIVE_INFINITY;
    const untilMs = window.untilMs ?? Number.POSITIVE_INFINITY;
    const out = emptyCounts();
    // Totals include the minute containing each endpoint.
    const first = minuteOf(sinceMs);
    const end = minuteOf(untilMs) + 1;
    const add = (counts: LedgerCounts) => addCounts(out, counts);
    for (const record of this.recordsFor(identity)) {
      if (record.buckets.size < 60 || end - first < 60) {
        visitMinutes(record.buckets, first, end, add, record);
        continue;
      }
      // Reading today's total again a minute later is free for an idle agent.
      const stop = Math.min(end, minuteOf(record.lastMs) + 1);
      if (record.total?.first !== first || record.total.end !== stop) {
        const counts = emptyCounts();
        visitMinutes(record.buckets, first, stop, value => addCounts(counts, value), record);
        record.total = { first, end: stop, counts };
      }
      add(record.total.counts);
    }
    const sent = (n: number) => { out.messagesSent += n; };
    for (const byMinute of this.sentFor(identity)) visitMinutes(byMinute, first, end, sent);
    return out;
  }

  liveState(identity: string): LedgerLiveState {
    let openRun: LedgerRunSpan | null = null;
    let openTool: LedgerToolSpan | null = null;
    let callingModel = false;
    let lastActivityMs: number | undefined;
    for (const record of this.recordsFor(identity)) {
      const run = this.newestOpenRun(record);
      if (run && (!openRun || run.startMs! > openRun.startMs!)) openRun = run;
      if (record.openTool === undefined) record.openTool = newestOpen(record.tools);
      const tool = record.openTool;
      if (tool && (!openTool || tool.startMs! > openTool.startMs!)) openTool = tool;
      if (record.openModelCalls.size > 0) callingModel = true;
      if (record.lastMs && (lastActivityMs === undefined || record.lastMs > lastActivityMs)) lastActivityMs = record.lastMs;
    }
    return { openRun: openRun ? { ...openRun } : null, openTool: openTool ? { ...openTool } : null, callingModel, ...(lastActivityMs !== undefined ? { lastActivityMs } : {}) };
  }

  hasOpenRun(identity: string): boolean {
    return this.recordsFor(identity).some((record) => this.newestOpenRun(record) !== null);
  }

  runSpans(identity: string | null, window: LedgerWindow = {}): LedgerRunSpan[] {
    return this.spansIn(identity, window, this.runOrder, (record) => record.runs.values());
  }

  toolSpans(identity: string | null, window: LedgerWindow = {}): LedgerToolSpan[] {
    return this.spansIn(identity, window, this.toolOrder, (record) => record.tools.values());
  }

  private spansIn<T extends TimedSpan>(
    identity: string | null,
    window: LedgerWindow,
    order: SpanOrder<T>,
    spansOf: (record: IdentityRecord) => Iterable<T>,
  ): T[] {
    const sinceMs = window.sinceMs ?? Number.NEGATIVE_INFINITY;
    const untilMs = window.untilMs ?? Number.POSITIVE_INFINITY;
    const out: T[] = [];
    if (identity === null) {
      const names = new Map<string, string>();
      for (const span of order.all(this.identityRecords.values(), spansOf)) {
        const start = spanStart(span);
        if (start > untilMs) break;
        if (span.endMs !== undefined && span.endMs < sinceMs) continue;
        const copy = { ...span };
        if (this.resolver) {
          let name = names.get(span.identity);
          if (!name) {
            name = this.canonical(span.identity) || span.identity;
            names.set(span.identity, name);
          }
          copy.identity = name;
        }
        out.push(copy);
      }
      return out;
    }
    for (const record of this.recordsFor(identity)) {
      let name: string | undefined;
      for (const span of spansOf(record)) {
        if ((span.endMs ?? Infinity) < sinceMs || spanStart(span) > untilMs) continue;
        name ??= this.canonical(span.identity) || span.identity;
        out.push({ ...span, identity: name });
      }
    }
    return out.sort((a, b) => spanStart(a) - spanStart(b));
  }

  traffic(window: LedgerWindow = {}): LedgerTraffic[] {
    const sinceMs = window.sinceMs ?? Number.NEGATIVE_INFINITY;
    const untilMs = window.untilMs ?? Number.POSITIVE_INFINITY;
    const pairs = new Map<string, LedgerTraffic>();
    for (const message of this.derivedMessages().messages) {
      if (message.atMs < sinceMs || message.atMs > untilMs) continue;
      const key = `${message.from}\u0000${message.to}`;
      const known = pairs.get(key);
      if (known) {
        known.count += 1;
        if (message.atMs > known.lastMs) known.lastMs = message.atMs;
      } else {
        pairs.set(key, { from: message.from, to: message.to, count: 1, lastMs: message.atMs });
      }
    }
    return [...pairs.values()].sort((a, b) => b.count - a.count || b.lastMs - a.lastMs).slice(0, MAX_PAIRS);
  }
}

export function createActivityLedger(options: ActivityLedgerOptions = {}): ActivityLedger {
  return new Ledger(options);
}

// ── React ─────────────────────────────────────────────────────────────

const EMPTY_LEDGER: ActivityLedger = createActivityLedger({ notifyMs: 0 });
const ActivityLedgerContext = React.createContext<ActivityLedger>(EMPTY_LEDGER);

/** Hands the console's ledger to the panels below. */
export function ActivityLedgerProvider({ ledger, children }: { ledger: ActivityLedger; children?: React.ReactNode }): React.JSX.Element {
  return React.createElement(ActivityLedgerContext.Provider, { value: ledger }, children);
}

/** What a panel reads: the ledger's selectors, and the clock its series end at. */
export interface ActivityLedgerView extends ActivityLedgerReader {
  nowMs: number;
}

export interface UseActivityLedgerOptions {
  /** A hidden view reads the empty ledger without a timer or live subscription. */
  paused?: boolean;
  /** Re-read on this interval too, so series slide with time (ms). */
  tickMs?: number;
}

/**
 * The console's activity ledger. Re-renders the caller when the ledger
 * changes (at most every notify interval, 250 ms) and, with `tickMs`, on
 * that clock. Without a provider it reads an empty ledger.
 */
export function useActivityLedger(options: UseActivityLedgerOptions = {}): ActivityLedgerView {
  const source = React.useContext(ActivityLedgerContext);
  const ledger = options.paused ? EMPTY_LEDGER : source;
  const version = React.useSyncExternalStore(ledger.subscribe, ledger.getVersion, ledger.getVersion);
  const [nowMs, setNowMs] = React.useState(() => Date.now());
  const tickMs = options.paused ? undefined : options.tickMs;
  React.useEffect(() => {
    if (!tickMs || tickMs <= 0) return undefined;
    const timer = setInterval(() => setNowMs(Date.now()), tickMs);
    return () => clearInterval(timer);
  }, [tickMs]);
  return React.useMemo<ActivityLedgerView>(() => ({
    version,
    nowMs: Math.max(nowMs, Date.now()),
    identities: () => ledger.identities(),
    series: (identity, metric, window) => ledger.series(identity, metric, window),
    totals: (identity, window) => ledger.totals(identity, window),
    liveState: (identity) => ledger.liveState(identity),
    hasOpenRun: (identity) => ledger.hasOpenRun(identity),
    runSpans: (identity, window) => ledger.runSpans(identity, window),
    toolSpans: (identity, window) => ledger.toolSpans(identity, window),
    traffic: (window) => ledger.traffic(window),
  }), [ledger, version, nowMs]);
}
