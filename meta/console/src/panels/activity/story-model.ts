// Today's story and day lanes (console v2 spec B4), built from the shared
// activity entries and the activity ledger: the day as rows people scan
// (a turn as one row, a run of one agent's quiet events folded into one),
// grouped by hour, and the lanes, spans, connectors and marks the
// Swimlanes chart draws. Pure module (no React).

import { compareDisplayNames } from "../../../../packages/console-core/src/display-order";
import type { FrameFamily, FrameSeverity } from "../../lib/frame-classifier";
import type { LedgerRunSpan, LedgerToolSpan } from "../../lib/activity-ledger";
import type { Tone } from "../../../../packages/console-components/src/panel-kit/tone";
import { createEntrySearch, isProblem, severityTone, strongerSeverity, type ActivityEntry } from "./activity-model";

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;

// ── Windows ───────────────────────────────────────────────────────────

export type TodayView = "day" | "3h" | "1h";

export interface TimeWindow {
  start: number;
  end: number;
}

/** Local midnight of the day `nowMs` falls in. */
export function startOfLocalDay(nowMs: number): number {
  const day = new Date(nowMs);
  day.setHours(0, 0, 0, 0);
  return day.getTime();
}

/** The time a Today view covers: the day from local midnight, or the last 3 hours or hour. */
export function todayWindow(view: TodayView, nowMs: number): TimeWindow {
  if (view === "1h") return { start: nowMs - HOUR, end: nowMs };
  if (view === "3h") return { start: nowMs - 3 * HOUR, end: nowMs };
  return { start: startOfLocalDay(nowMs), end: nowMs };
}

/** The bins a view's trends count in: about 12 to 24 of a nice size (5 or
 * 15 minutes, an hour), so a day that began an hour ago still reads as a
 * trend. */
export function todayBins(view: TodayView, window: TimeWindow): { bins: number; binMs: number } {
  const span = Math.max(MINUTE, window.end - window.start);
  const steps = [5 * MINUTE, 10 * MINUTE, 15 * MINUTE, 30 * MINUTE, HOUR, 2 * HOUR];
  const wanted = view === "day" ? span / 24 : span / 12;
  const binMs = steps.find((step) => step >= wanted) ?? 2 * HOUR;
  return { bins: Math.max(1, Math.ceil(span / binMs)), binMs };
}

export function inWindow(atMs: number, window: TimeWindow): boolean {
  return atMs >= window.start && atMs <= window.end;
}

function activityBoundary(entries: readonly ActivityEntry[], atMs: number, afterTies: boolean) {
  let lo = 0;
  let hi = entries.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    const time = entries[mid].atMs;
    if (time > atMs || (afterTies && time === atMs)) lo = mid + 1;
    else hi = mid;
  }
  return lo;
}

/** The live feed and ledger clock can advance on different renders.
 * Keep the same array when a new event lands outside the current view.
 * Both boundaries are inclusive, even for equal timestamps. */
export function createActivityWindow() {
  let held: { source: ActivityEntry[]; start: number; end: number; slice: ActivityEntry[] } | undefined;
  return (entries: ActivityEntry[], window: TimeWindow) => {
    const start = activityBoundary(entries, window.end, false);
    const end = Math.max(start, activityBoundary(entries, window.start, true));
    if (held?.source === entries && held.start === start && held.end === end) return held.slice;
    const previous = held?.slice;
    let same = previous?.length === end - start;
    if (same && previous) for (let i = 0; i < previous.length; i++) {
      if (previous[i] !== entries[start + i]) {
        same = false;
        break;
      }
    }
    const slice = same && previous ? previous : start === 0 && end === entries.length ? entries : entries.slice(start, end);
    held = { source: entries, start, end, slice };
    return slice;
  };
}

// ── Filters ───────────────────────────────────────────────────────────

export type StoryFilter = "all" | "problems" | "approvals" | "messages" | "memory" | "lifecycle";

export const STORY_FILTERS: ReadonlyArray<{ id: StoryFilter; label: string }> = [
  { id: "all", label: "All" },
  { id: "problems", label: "Problems" },
  { id: "approvals", label: "Approvals" },
  { id: "messages", label: "Messages" },
  { id: "memory", label: "Memory" },
  { id: "lifecycle", label: "Lifecycle" },
];

const FAMILY_FILTER: Partial<Record<FrameFamily, StoryFilter>> = {
  approval: "approvals",
  message: "messages",
  memory: "memory",
  lifecycle: "lifecycle",
};

export function entryPassesFilter(entry: ActivityEntry, filter: StoryFilter): boolean {
  if (filter === "all") return true;
  if (filter === "problems") return isProblem(entry);
  return FAMILY_FILTER[entry.family] === filter;
}

/** How many entries each filter keeps. */
export function filterCounts(entries: readonly ActivityEntry[]): Record<StoryFilter, number> {
  const counts: Record<StoryFilter, number> = { all: entries.length, problems: 0, approvals: 0, messages: 0, memory: 0, lifecycle: 0 };
  for (const entry of entries) {
    if (isProblem(entry)) counts.problems += 1;
    const filter = FAMILY_FILTER[entry.family];
    if (filter) counts[filter] += 1;
  }
  return counts;
}

// ── Story rows ────────────────────────────────────────────────────────

/** One event on its own. */
export interface StoryEvent {
  kind: "event";
  key: string;
  entry: ActivityEntry;
  actor: string | null;
  atMs: number;
  severity: FrameSeverity;
}

/** One turn of an agent: its request, what it did and how it ended. */
export interface StoryTurn {
  kind: "turn";
  key: string;
  actor: string;
  interactionId?: string;
  /** Oldest first. */
  entries: ActivityEntry[];
  request?: ActivityEntry;
  outcome?: ActivityEntry;
  startMs: number;
  /** The turn's latest event. */
  atMs: number;
  severity: FrameSeverity;
}

/** A run of one agent's quiet rows within an hour, folded into one. */
export interface StoryFold {
  kind: "fold";
  key: string;
  actor: string;
  /** Newest first. */
  rows: Array<StoryEvent | StoryTurn>;
  startMs: number;
  atMs: number;
  severity: FrameSeverity;
}

export type StoryRow = StoryEvent | StoryTurn | StoryFold;

export interface StoryHour {
  key: string;
  startMs: number;
  /** Newest first. */
  rows: StoryRow[];
  /** Events in the hour. */
  count: number;
}

/** Families that belong to the turn they happen in. */
const TURN_FAMILIES: ReadonlySet<FrameFamily> = new Set(["turn", "tool", "message", "workgraph"]);
/** Fold runs of at least this many quiet rows of one agent. */
const FOLD_MIN = 3;

/** The entries of a row, oldest first. */
export function rowEntries(row: StoryRow): ActivityEntry[] {
  if (row.kind === "event") return [row.entry];
  if (row.kind === "turn") return row.entries;
  return row.rows.slice().reverse().flatMap(rowEntries);
}

function eventRow(entry: ActivityEntry): StoryEvent {
  return { kind: "event", key: `event:${entry.key}`, entry, actor: entry.actor, atMs: entry.atMs, severity: entry.severity };
}

function turnRow(actor: string, interactionId: string, entries: ActivityEntry[]): StoryTurn | StoryEvent {
  return entries.length === 1 ? eventRow(entries[0]) : turnDetails(actor, interactionId, entries);
}

/** A lane can have a run with just one recorded event, or only a run
 * ID. Neither case should open a different turn by the same agent. */
export function turnForSpan(entries: readonly ActivityEntry[], span: Pick<SpanSpec, "agent" | "interactionId" | "runId">): StoryTurn | undefined {
  const members = entries.filter(entry => {
    if (entry.actor !== span.agent || !TURN_FAMILIES.has(entry.family)) return false;
    if (span.runId && entry.runId) return span.runId === entry.runId;
    return Boolean(span.interactionId && span.interactionId === entry.interactionId);
  });
  if (!members.length) return undefined;
  const interactionId = span.interactionId ?? members.find(entry => entry.interactionId)?.interactionId;
  return turnDetails(span.agent, interactionId, members);
}

function turnDetails(actor: string, interactionId: string | undefined, entries: ActivityEntry[]): StoryTurn {
  const ordered = entries.slice().sort((a, b) => a.atMs - b.atMs);
  const request = ordered.find((entry) => entry.frame.event === "user_input" || entry.frame.event === "interaction_started");
  const outcome = [...ordered].reverse().find((entry) => entry.span?.kind === "run" && entry.span.edge === "end");
  let severity: FrameSeverity = "info";
  for (const entry of ordered) severity = strongerSeverity(severity, entry.severity);
  return {
    kind: "turn",
    key: `turn:${actor}:${interactionId ?? ordered[0].runId}`,
    actor,
    interactionId,
    entries: ordered,
    ...(request ? { request } : {}),
    ...(outcome ? { outcome } : {}),
    startMs: ordered[0].atMs,
    atMs: ordered[ordered.length - 1].atMs,
    severity,
  };
}

function rowActor(row: StoryEvent | StoryTurn): string | null {
  return row.actor;
}

/** Whether a row may fold into its agent's run of quiet rows. */
function foldable(row: StoryEvent | StoryTurn): boolean {
  if (row.severity !== "info") return false;
  if (row.kind === "event" && (row.entry.family === "approval" || row.entry.family === "lifecycle")) return false;
  return rowActor(row) !== null;
}

function foldRuns(rows: Array<StoryEvent | StoryTurn>): StoryRow[] {
  const out: StoryRow[] = [];
  let index = 0;
  while (index < rows.length) {
    const row = rows[index];
    const actor = rowActor(row);
    if (!foldable(row) || actor === null) {
      out.push(row);
      index += 1;
      continue;
    }
    let end = index + 1;
    while (end < rows.length && foldable(rows[end]) && rowActor(rows[end]) === actor) end += 1;
    if (end - index >= FOLD_MIN) {
      const run = rows.slice(index, end);
      let startMs = Infinity;
      for (const item of run) startMs = Math.min(startMs, item.kind === "turn" ? item.startMs : item.atMs);
      out.push({
        kind: "fold",
        key: `fold:${actor}:${run[run.length - 1].key}`,
        actor,
        rows: run,
        startMs,
        atMs: row.atMs,
        severity: "info",
      });
    } else {
      for (let i = index; i < end; i++) out.push(rows[i]);
    }
    index = end;
  }
  return out;
}

/** The start of the local hour a time falls in. */
export function startOfLocalHour(atMs: number): number {
  const hour = new Date(atMs);
  hour.setMinutes(0, 0, 0);
  return hour.getTime();
}

export interface StoryOptions {
  filter?: StoryFilter;
  query?: string;
  search?: ReturnType<typeof createEntrySearch>;
  nameOf?: (agent: string) => string;
}

/**
 * The story: the entries that pass the filter and search, a turn's events
 * as one row (its request, its tool calls and messages, its end), the rest
 * one row each, grouped by local hour (newest first), with runs of one
 * agent's quiet rows folded. Problems, approvals and lifecycle events never
 * fold away.
 */
export function buildStory(entries: readonly ActivityEntry[], options: StoryOptions = {}): StoryHour[] {
  return groupStory(matchingEntries(entries, options));
}

function matchingEntries(entries: readonly ActivityEntry[], options: StoryOptions) {
  const filter = options.filter ?? "all";
  const needle = options.query?.trim().toLowerCase();
  if (filter === "all" && !needle) return entries;
  const search = options.search ?? createEntrySearch(options.nameOf ?? (agent => agent));
  return entries.filter(entry => entryPassesFilter(entry, filter) && (!needle || search(entry, needle)));
}

type Unfolded = StoryEvent | StoryTurn;
interface TurnGroup {
  members: ActivityEntry[];
  count: number;
  row?: Unfolded;
}

interface StoryCache {
  keys: WeakMap<ActivityEntry, string>;
  events: WeakMap<ActivityEntry, StoryEvent>;
  turns: Map<string, TurnGroup>;
}

function sameEntries(a: readonly ActivityEntry[], b: readonly ActivityEntry[]) {
  if (a === b) return true;
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

/** One story per Today panel. A moving time window can contain exactly
 * the same events. On a change, reuse a turn only when its whole ordered
 * membership still matches, including under a different search/filter. */
export function createStoryProjection() {
  const cache: StoryCache = { keys: new WeakMap(), events: new WeakMap(), turns: new Map() };
  let previous: readonly ActivityEntry[] = [];
  let hours: StoryHour[] = [];
  return (entries: readonly ActivityEntry[], options: StoryOptions = {}) => {
    const kept = matchingEntries(entries, options);
    if (!sameEntries(previous, kept)) {
      hours = rollStory(previous, kept, hours, cache) ?? groupStory(kept, cache);
      previous = kept;
    }
    return hours;
  };
}

function turnKey(entry: ActivityEntry, cache?: StoryCache) {
  if (!entry.actor || !entry.interactionId || !TURN_FAMILIES.has(entry.family)) return undefined;
  let key = cache?.keys.get(entry);
  if (key === undefined) {
    key = `${entry.actor}\u0000${entry.interactionId}`;
    cache?.keys.set(entry, key);
  }
  return key;
}

function standalone(entry: ActivityEntry, cache?: StoryCache): StoryEvent {
  let event = cache?.events.get(entry);
  if (!event) {
    event = eventRow(entry);
    cache?.events.set(entry, event);
  }
  return event;
}

/** A live window grows at the front and expires at the back. Revisit
 * only the affected turns if retained event keys stay in the same order.
 * A corrected copy can replace a row, but a change of turn, reordering
 * or a history insertion in the middle goes through full grouping. */
function rollStory(
  previous: readonly ActivityEntry[], kept: readonly ActivityEntry[], hours: StoryHour[], cache: StoryCache,
): StoryHour[] | undefined {
  if (!previous.length || !kept.length) return undefined;
  let added = 0;
  while (added < kept.length && kept[added].key !== previous[0].key && added < 128) added++;
  const overlap = kept.length - added;
  if (!overlap || overlap > previous.length || previous.length - overlap > 128) return undefined;
  const stale = new Set<Unfolded>();
  const fresh: Unfolded[] = [];
  const corrections = new Map<ActivityEntry, ActivityEntry>();
  const changed = new Map<string, { members: ActivityEntry[]; expired: number }>();
  const touch = (key: string) => {
    let change = changed.get(key);
    if (!change) {
      change = { members: [], expired: 0 };
      changed.set(key, change);
    }
    return change;
  };
  for (let i = 0; i < overlap; i++) {
    const next = kept[added + i];
    const old = previous[i];
    if (next === old) continue;
    if (next.key !== old.key || corrections.size >= 128) return undefined;
    const key = turnKey(next, cache);
    if (key !== turnKey(old, cache)) return undefined;
    corrections.set(old, next);
    if (key) touch(key);
    else {
      stale.add(standalone(old, cache));
      fresh.push(standalone(next, cache));
    }
  }
  for (let i = 0; i < added; i++) {
    const key = turnKey(kept[i], cache);
    if (key) touch(key).members.push(kept[i]);
    else fresh.push(standalone(kept[i], cache));
  }
  for (let i = overlap; i < previous.length; i++) {
    const key = turnKey(previous[i], cache);
    if (key) touch(key).expired++;
    else stale.add(standalone(previous[i], cache));
  }
  for (const [key, { members, expired }] of changed) {
    const old = cache.turns.get(key);
    if (old?.row) stale.add(old.row);
    if (old) for (let i = 0; i < old.members.length - expired; i++) {
      const entry = old.members[i];
      members.push(corrections.get(entry) ?? entry);
    }
    if (!members.length) {
      cache.turns.delete(key);
      continue;
    }
    const row = turnRow(members[0].actor!, members[0].interactionId!, members);
    cache.turns.set(key, { members, row, count: 0 });
    fresh.push(row);
  }
  return groupHours(fresh, hours, stale);
}

function groupStory(kept: readonly ActivityEntry[], cache?: StoryCache): StoryHour[] {
  const turns = cache?.turns ?? new Map<string, TurnGroup>();
  const ordered: TurnGroup[] = [];
  const rows: Unfolded[] = [];
  for (const entry of kept) {
    const key = turnKey(entry, cache);
    if (key) {
      let turn = turns.get(key);
      if (!turn) {
        turn = { members: [], count: 0 };
        turns.set(key, turn);
      }
      if (!turn.count) ordered.push(turn);
      // The public row owns a separate, chronological copy. Only change
      // the private input sequence, starting at its first difference.
      if (turn.members[turn.count] !== entry) {
        turn.members.length = turn.count;
        turn.members.push(entry);
        turn.row = undefined;
      }
      turn.count++;
      continue;
    }
    rows.push(standalone(entry, cache));
  }
  if (turns.size !== ordered.length) {
    for (const [key, turn] of turns) if (!turn.count) turns.delete(key);
  }
  for (const turn of ordered) {
    const { members, count } = turn;
    const head = members[0];
    if (members.length !== count) {
      members.length = count;
      turn.row = undefined;
    }
    turn.row ??= turnRow(head.actor!, head.interactionId!, members);
    rows.push(turn.row);
    turn.count = 0;
  }
  return groupHours(rows);
}

/** A turn's latest event chooses its hour. An update can take it out of
 * one hour and insert it into another, changing adjacent folds in both. */
function groupHours(fresh: Unfolded[], previous: StoryHour[] = [], stale?: Set<Unfolded>): StoryHour[] {
  const hours = new Map<number, Unfolded[]>();
  const result: StoryHour[] = [];
  if (stale) for (const row of stale) hours.set(startOfLocalHour(row.atMs), []);
  for (const row of fresh) {
    const hour = startOfLocalHour(row.atMs);
    const list = hours.get(hour);
    if (list) list.push(row);
    else hours.set(hour, [row]);
  }
  for (const hour of previous) {
    const list = hours.get(hour.startMs);
    if (!list) {
      result.push(hour);
      continue;
    }
    for (const row of hour.rows) {
      if (row.kind === "fold") {
        for (const child of row.rows) if (!stale?.has(child)) list.push(child);
      } else if (!stale?.has(row)) list.push(row);
    }
  }
  for (const [startMs, rows] of hours) {
    if (!rows.length) continue;
    rows.sort((a, b) => b.atMs - a.atMs || (a.key < b.key ? -1 : 1));
    result.push({
      key: `hour:${startMs}`,
      startMs,
      rows: foldRuns(rows),
      count: rows.reduce((sum, row) => sum + (row.kind === "turn" ? row.entries.length : 1), 0),
    });
  }
  return result.sort((a, b) => b.startMs - a.startMs);
}

/** Every row of a story, hours flattened, newest first. */
export function storyRows(hours: readonly StoryHour[]): StoryRow[] {
  return hours.flatMap((hour) => hour.rows);
}

// ── Words for rows ────────────────────────────────────────────────────

function countWords(count: number, one: string, many = `${one}s`): string {
  return `${count} ${count === 1 ? one : many}`;
}

/**
 * What a turn did besides its request and its end: "messaged Billing 13
 * times", "used 2 tools", "1 tool timed out". Agents by `nameOf`.
 */
export function turnFacts(turn: StoryTurn, nameOf: (agent: string) => string): string[] {
  const facts: string[] = [];
  const messages = turn.entries.filter((entry) => entry.family === "message" && entry.actor === turn.actor && !entry.refused);
  if (messages.length) {
    const targets = [...new Set(messages.map((entry) => entry.target).filter((target): target is string => Boolean(target)))];
    if (targets.length === 1) {
      facts.push(messages.length === 1 ? `messaged ${nameOf(targets[0])}` : `messaged ${nameOf(targets[0])} ${messages.length} times`);
    } else if (targets.length > 1) {
      facts.push(`sent ${countWords(messages.length, "message")} to ${countWords(targets.length, "agent")}`);
    } else {
      facts.push(`sent ${countWords(messages.length, "message")}`);
    }
  }
  const tools = turn.entries.filter((entry) => (entry.family === "tool" || entry.family === "workgraph") && entry.severity === "info");
  if (tools.length) facts.push(`used ${countWords(tools.length, "tool")}`);
  const problems = turn.entries.filter((entry) => entry !== turn.outcome && isProblem(entry));
  for (const problem of problems.slice(0, 2)) facts.push(problem.title.toLowerCase());
  if (problems.length > 2) facts.push(`${problems.length - 2} more problems`);
  return facts;
}

/** How a turn ended, in words: "replied", "failed", "was stopped", "still working". */
export function turnOutcomeWords(turn: StoryTurn): { text: string; tone: Tone } | null {
  const outcome = turn.outcome;
  if (!outcome) return turn.request ? { text: "no reply yet", tone: "neutral" } : null;
  const result = outcome.span?.outcome;
  if (result === "failed") return { text: outcome.title === "Turn dropped" ? "dropped" : "failed", tone: outcome.tone };
  if (result === "cancelled") return { text: outcome.title.replace(/^Turn /, "").toLowerCase(), tone: "neutral" };
  return { text: "replied", tone: "ok" };
}

/** A fold's summary after the agent's name: "13 messages to Billing · 2 turns". */
export function foldFacts(fold: StoryFold, nameOf: (agent: string) => string): string[] {
  const entries = fold.rows.flatMap(rowEntries);
  const facts: string[] = [];
  const turns = fold.rows.filter((row) => row.kind === "turn"
    || (row.entry.span?.kind === "run" && row.entry.span.edge === "end")).length;
  if (turns) facts.push(countWords(turns, "turn"));
  const messages = entries.filter((entry) => entry.family === "message" && entry.actor === fold.actor && !entry.refused);
  if (messages.length) {
    const targets = [...new Set(messages.map((entry) => entry.target).filter((target): target is string => Boolean(target)))];
    facts.push(targets.length === 1
      ? `${countWords(messages.length, "message")} to ${nameOf(targets[0])}`
      : `${countWords(messages.length, "message")}${targets.length ? ` to ${countWords(targets.length, "agent")}` : ""}`);
  }
  const tools = entries.filter((entry) => entry.family === "tool" || entry.family === "workgraph").length;
  if (tools) facts.push(countWords(tools, "tool call"));
  const memory = entries.filter((entry) => entry.family === "memory").length;
  if (memory) facts.push(countWords(memory, "memory event"));
  if (!facts.length) facts.push(countWords(entries.length, "event"));
  return facts;
}

// ── Lanes ─────────────────────────────────────────────────────────────

export const QUIETER_LANE = "__quieter";
export const PROBLEMS_LANE = "__problems";

export interface LaneSpec {
  id: string;
  /** The agent's key (null for the folded lane). */
  agent: string | null;
  label: string;
  live?: boolean;
  /** The folded lane of quieter agents: the agents it holds. */
  agents?: string[];
}

export type SpanState = "done" | "live" | "failed" | "cancelled";

export interface SpanSpec {
  id: string;
  lane: string;
  agent: string;
  start: number;
  /** Open while the turn runs. */
  end?: number;
  state: SpanState;
  /** Tool call times inside the span. */
  ticks: number[];
  runId?: string;
  interactionId?: string;
  label: string;
}

export interface LinkSpec {
  id: string;
  from: string;
  to: string;
  at: number;
  label: string;
  entryKey: string;
}

export type MarkShape = "diamond" | "triangle" | "hollow-diamond" | "square" | "dot";

export interface MarkSpec {
  id: string;
  lane: string;
  at: number;
  shape: MarkShape;
  tone: Tone;
  label: string;
  entryKey: string;
}

export interface LaneModel {
  lanes: LaneSpec[];
  spans: SpanSpec[];
  links: LinkSpec[];
  marks: MarkSpec[];
  /** The PROBLEMS lane's marks. */
  problems: MarkSpec[];
  /** A recipient or located agent may have no activity of its own. */
  active: number;
  /** All agents with activity, message recipients and a direct selection. */
  ranked: string[];
  working: number;
  page: number;
  pages: number;
  /** Agents in the folded lane. */
  quieter: string[];
}

/** Bound a chart zoom to all its marks, including off-page handoffs.
 * The header, filter counts and story still use the original window. */
export function fitLaneTime(model: LaneModel, window: TimeWindow): TimeWindow | null {
  let first = Infinity;
  let last = -Infinity;
  for (const span of model.spans) {
    first = Math.min(first, span.start);
    last = Math.max(last, span.end ?? window.end);
  }
  for (const series of [model.links, model.marks, model.problems]) {
    for (const item of series) {
      first = Math.min(first, item.at);
      last = Math.max(last, item.at);
    }
  }
  // With only one instant there is nothing to separate. Keep enough
  // room for the minute ticks, even on a burst of very short turns.
  if (!(last > first)) return null;
  const duration = Math.max(2 * MINUTE, Math.ceil((last - first) * 1.15));
  if (duration >= window.end - window.start) return null;
  const start = Math.max(window.start, Math.min(window.end - duration, Math.floor((first + last - duration) / 2)));
  return { start, end: start + duration };
}

export interface LaneModelInput {
  entries: readonly ActivityEntry[];
  runs: readonly LedgerRunSpan[];
  tools: readonly LedgerToolSpan[];
  window: TimeWindow;
  nameOf: (agent: string) => string;
  /** Agents working now (open turns), for the lane's live mark. */
  isLive?: (agent: string) => boolean;
  /** At most this many lanes before the folded one (12). */
  maxLanes?: number;
  /** Zero-based page of individually named agents. */
  page?: number;
  /** A collapsed chart still reports active and working agents. */
  summaryOnly?: boolean;
  /** Working agents the roster knows about before their first event here. */
  workingAgents?: readonly string[];
  /** Agents whose lanes show even when quiet (a selection). */
  pinned?: readonly string[];
}

function spanState(run: LedgerRunSpan): SpanState {
  if (run.endMs === undefined) return "live";
  if (run.outcome === "failed") return "failed";
  if (run.outcome === "cancelled") return "cancelled";
  return "done";
}

const SPAN_WORDS: Readonly<Record<SpanState, string>> = {
  done: "finished",
  live: "working now",
  failed: "failed",
  cancelled: "stopped",
};

function clock(atMs: number): string {
  const date = new Date(atMs);
  return `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
}

// A busy agent can have thousands of calls. Index the sorted list
// once so each turn scans only its own interval, inclusive of both ends.
function ticksIn(times: readonly number[] | undefined, start: number, end: number, previous?: number[]): number[] {
  if (!times?.length) return previous?.length === 0 ? previous : [];
  let lo = 0;
  let hi = times.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (times[mid] < start) lo = mid + 1;
    else hi = mid;
  }
  let until = lo;
  while (until < times.length && times[until] <= end) until++;
  if (previous && previous.length === until - lo) {
    let i = 0;
    while (i < previous.length && previous[i] === times[lo + i]) i++;
    if (i === previous.length) return previous;
  }
  return times.slice(lo, until);
}

/**
 * The Swimlanes chart's model for a window: one lane per agent, the busiest
 * first (`maxLanes`, then one folded lane of ticks for the quieter ones),
 * turns as spans with their tool calls as ticks, messages as connectors
 * between lanes, approvals and lifecycle events as marks, and the problems
 * lined up on top.
 */
export function buildLaneModel(input: LaneModelInput): LaneModel {
  return lanePage(laneData(input), input);
}

interface TurnSpan {
  rawStart?: number;
  name: string;
  span: SpanSpec;
}

type LaneData = Omit<LaneModel, "quieter" | "page" | "pages">;

/** A change of agent page only changes which lanes are folded. Keep
 * ranking, labels and tool positions independent of the visible page.
 * When new data does arrive, carry over unchanged spans from one
 * snapshot, never a growing history of zooms or time windows. */
export function createLaneProjection() {
  let previous: LaneModelInput | undefined;
  let data: LaneData | undefined;
  let spans = new Map<string, TurnSpan>();
  return (input: LaneModelInput): LaneModel => {
    if (!previous || !data || previous.entries !== input.entries || previous.runs !== input.runs
      || previous.summaryOnly !== input.summaryOnly || previous.tools !== input.tools || previous.nameOf !== input.nameOf || previous.isLive !== input.isLive
      || previous.workingAgents !== input.workingAgents || previous.window.start !== input.window.start
      || previous.window.end !== input.window.end || (previous.page === undefined) !== (input.page === undefined)
      || previous.pinned?.length !== input.pinned?.length || input.pinned?.some((id, i) => previous?.pinned?.[i] !== id)) {
      const current = new Map<string, TurnSpan>();
      data = laneData(input, spans, current);
      spans = current;
      previous = input;
    }
    return lanePage(data, input);
  };
}

function laneData(input: LaneModelInput, previous?: Map<string, TurnSpan>, current?: Map<string, TurnSpan>): LaneData {
  const { window } = input;
  const names = new Map<string, string>();
  const nameOf = (agent: string) => {
    let name = names.get(agent);
    if (name === undefined) {
      name = input.nameOf(agent);
      names.set(agent, name);
    }
    return name;
  };
  const runs = input.runs.filter((run) => {
    const start = run.startMs ?? run.endMs ?? 0;
    const end = run.endMs ?? Number.POSITIVE_INFINITY;
    return end >= window.start && start <= window.end;
  });
  const activity = new Map<string, number>();
  const bump = (agent: string | null | undefined, by = 1) => {
    if (agent) activity.set(agent, (activity.get(agent) ?? 0) + by);
  };
  const recipients = new Set<string>();
  const links: LinkSpec[] = [];
  const marks: MarkSpec[] = [];
  const problems: MarkSpec[] = [];
  for (const entry of input.entries) {
    if (!inWindow(entry.atMs, window)) continue;
    bump(entry.actor);
    if (entry.family === "message" && entry.actor && entry.target && !entry.refused && entry.actor !== entry.target) {
      const from = entry.actor;
      const to = entry.target;
      recipients.add(to);
      if (!input.summaryOnly) {
        links.push({
          id: `link:${entry.key}`,
          from,
          to,
          at: entry.atMs,
          label: `${nameOf(from)} to ${nameOf(to)}, ${clock(entry.atMs)}${entry.snippet ? `: ${entry.snippet}` : ""}`,
          entryKey: entry.key,
        });
      }
    }
    if (input.summaryOnly) continue;
    const lane = entry.actor;
    if (lane && entry.family === "approval") {
      marks.push({ id: `mark:${entry.key}`, lane, at: entry.atMs, shape: "hollow-diamond", tone: entry.tone === "crit" ? "crit" : entry.tone, label: `${entry.title}, ${clock(entry.atMs)}`, entryKey: entry.key });
    } else if (lane && entry.family === "lifecycle") {
      marks.push({ id: `mark:${entry.key}`, lane, at: entry.atMs, shape: "square", tone: entry.tone, label: `${nameOf(entry.actor ?? "")}: ${entry.title.toLowerCase()}, ${clock(entry.atMs)}`, entryKey: entry.key });
    }
    if (isProblem(entry)) {
      problems.push({
        id: `problem:${entry.key}`,
        lane: PROBLEMS_LANE,
        at: entry.atMs,
        shape: entry.severity === "crit" ? "diamond" : "triangle",
        tone: severityTone(entry.severity),
        label: `${entry.title}${entry.actor ? `, ${nameOf(entry.actor)}` : ""}, ${clock(entry.atMs)}`,
        entryKey: entry.key,
      });
    }
  }
  for (const run of runs) bump(run.identity, 2);
  for (const agent of input.workingAgents ?? []) bump(agent, 0);
  const active = activity.size;
  // A handoff can precede the recipient's first frame. Keep the route
  // visible without counting a quiet recipient as another active agent.
  for (const recipient of recipients) bump(recipient, 0);
  for (const agent of input.pinned ?? []) if (!activity.has(agent)) activity.set(agent, 0);
  const ranked = [...activity.entries()]
    .sort(([a, x], [b, y]) => y - x || compareDisplayNames(nameOf(a), nameOf(b)))
    .map(([agent]) => agent);
  const pinned = new Set(input.pinned ?? []);
  // A directly located agent stays on the first page even as new
  // events change the activity order.
  if (input.page !== undefined && pinned.size) {
    ranked.sort((a, b) => Number(pinned.has(b)) - Number(pinned.has(a)));
  }
  const lanes: LaneSpec[] = ranked.map(agent => ({
    id: agent, agent, label: nameOf(agent), ...(input.isLive?.(agent) ? { live: true } : {}),
  }));
  const working = lanes.reduce((count, lane) => count + Number(Boolean(lane.live)), 0);
  if (input.summaryOnly) return { lanes, ranked, active, working, spans: [], links, marks, problems };
  const toolsByAgent = new Map<string, number[]>();
  for (const tool of input.tools) {
    const at = tool.startMs ?? tool.endMs;
    if (at === undefined || !inWindow(at, window)) continue;
    const list = toolsByAgent.get(tool.identity);
    if (list) list.push(at);
    else toolsByAgent.set(tool.identity, [at]);
  }
  for (const times of toolsByAgent.values()) times.sort((a, b) => a - b);
  const spans: SpanSpec[] = [];
  for (const run of runs) {
    const lane = run.identity;
    if (!lane) continue;
    const state = spanState(run);
    const start = Math.max(window.start, run.startMs ?? run.endMs ?? window.start);
    const end = run.endMs === undefined ? undefined : Math.min(window.end, run.endMs);
    const until = end ?? window.end;
    const old = previous?.get(run.key);
    const held = old?.span;
    const ticks = ticksIn(toolsByAgent.get(run.identity), start, until, held?.ticks);
    const name = nameOf(run.identity);
    if (old && held && held.agent === run.identity && old.name === name && old.rawStart === run.startMs
      && held.start === start && held.end === end && held.state === state && held.ticks === ticks
      && held.runId === run.runId && held.interactionId === run.interactionId) {
      spans.push(held);
      current?.set(run.key, old);
      continue;
    }
    const duration = end !== undefined && run.startMs !== undefined ? ` · ${Math.max(1, Math.round((end - run.startMs) / 1000))} s` : "";
    const span: SpanSpec = {
      // A run ID alone can be reused by two different agents.
      id: run.key,
      lane,
      agent: run.identity,
      start,
      ...(end !== undefined ? { end } : {}),
      state,
      ticks,
      ...(run.runId ? { runId: run.runId } : {}),
      ...(run.interactionId ? { interactionId: run.interactionId } : {}),
      label: `${name}'s turn, ${clock(start)}${end !== undefined ? `-${clock(end)}` : ""}${duration}, ${SPAN_WORDS[state]}${ticks.length ? `, ${countWords(ticks.length, "tool call")}` : ""}`,
    };
    spans.push(span);
    current?.set(run.key, { name, rawStart: run.startMs, span });
  }

  return { lanes, spans, links, marks, problems, ranked, active, working };
}

function lanePage(data: LaneData, input: LaneModelInput): LaneModel {
  const { ranked } = data;
  const maxLanes = Math.max(1, input.maxLanes ?? 12);
  const pages = ranked.length > maxLanes + 1 ? Math.ceil(ranked.length / maxLanes) : 1;
  if (pages === 1) return { ...data, page: 0, pages, quieter: [] };
  const page = Math.max(0, Math.min(input.page ?? 0, pages - 1));
  const lanes = data.lanes.slice(page * maxLanes, (page + 1) * maxLanes);
  const shown = new Set(lanes.map(lane => lane.id));
  if (input.page === undefined) {
    for (const agent of input.pinned ?? []) {
      if (shown.has(agent)) continue;
      const lane = data.lanes.find(candidate => candidate.id === agent);
      if (lane) {
        shown.add(agent);
        lanes.push(lane);
      }
    }
  }
  const quieter = ranked.filter(agent => !shown.has(agent));
  if (!quieter.length) return { ...data, lanes, page, pages, quieter };
  const label = input.page === undefined
    ? `+${quieter.length} quieter ${quieter.length === 1 ? "agent" : "agents"}`
    : `+${quieter.length} ${quieter.length === 1 ? "other" : "others"}`;
  lanes.push({ id: QUIETER_LANE, agent: null, label, agents: quieter });
  const laneOf = (agent: string) => shown.has(agent) ? agent : QUIETER_LANE;
  const spans = data.spans.map(span => shown.has(span.lane) ? span : { ...span, lane: QUIETER_LANE });
  const marks = data.marks.map(mark => shown.has(mark.lane) ? mark : { ...mark, lane: QUIETER_LANE });
  const links = data.links.map(link => ({ ...link, from: laneOf(link.from), to: laneOf(link.to) }));
  return { ...data, lanes, spans, links, marks, quieter, page, pages };
}
