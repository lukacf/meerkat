// The activity model the Today, Logs and Signals panels share (console v2
// spec B4-B6): every frame the console holds, from the live buffer and the
// agents' history logs, read once through the shared frame classifier and
// kept as one entry per logical event. A frame and its saved history copy
// are one entry, and so are the two ends of one message between agents
// (the sender's call and the recipient's notice), so no panel lists an event
// twice. Pure module (no React): node test bundles load it too.

import type { ConsoleFrame } from "../../types";
import { turnSender, turnSenderVersion } from "../../lib/turn-origin";
import {
  classifyFrame,
  frameSentence,
  type ClassifiedFrame,
  type FrameFamily,
  type FrameSegment,
  type FrameSeverity,
  type FrameSpan,
} from "../../lib/frame-classifier";
import { consoleFrameRowKey } from "../../../../packages/console-core/src/timeline-recovery";
import {
  EMPTY_AGENT_DIRECTORY,
  agentDisplayName,
  type AgentDirectory,
} from "../../../../packages/console-components/src/panel-kit/agents";
import type { Tone } from "../../../../packages/console-components/src/panel-kit/tone";

type Data = Record<string, unknown>;

export interface ActivityEntry {
  /** The event's key: the classifier's event key, or for a message the key
   * its two ends share. Unique in a list. */
  key: string;
  /** The React key of the row showing it: the shown copy's id and version. */
  rowKey: string;
  /** The copy the row shows: a live frame before a saved history copy, and
   * for a message the sender's call. */
  frame: ConsoleFrame;
  /** Every copy of the event the console holds, oldest first. */
  frames: ConsoleFrame[];
  /** When it happened: the earliest copy's time. */
  atMs: number;
  classified: ClassifiedFrame;
  family: FrameFamily;
  familyWord: string;
  severity: FrameSeverity;
  tone: Tone;
  title: string;
  /** The sentence, agents by key. */
  segments: FrameSegment[];
  snippet?: string;
  /** The agent the event belongs to (its lane); null for the console's and
   * the system's own events. */
  actor: string | null;
  /** The other agent: a message's recipient. */
  target?: string;
  span?: FrameSpan;
  durationMs?: number;
  interactionId?: string;
  runId?: string;
  /** A message the send's result refused: it never reached the recipient. */
  refused?: boolean;
}

const PEER_TOOLS: ReadonlySet<string> = new Set(["send_message", "send_request", "send_response", "reply_to_peer"]);
/** How far apart the two ends of one message may be stamped. */
const MESSAGE_TWIN_MS = 120_000;

function recordOf(value: unknown): Data {
  return value && typeof value === "object" && !Array.isArray(value) ? value as Data : {};
}

function textValue(value: unknown): string {
  return typeof value === "string" ? value.trim() : "";
}

function frameAgent(frame: ConsoleFrame): string | null {
  const identity = frame.identity?.trim();
  return identity && identity !== "_system" ? identity : null;
}

/** The run a frame belongs to, from the frame or its payload. */
export function frameRunId(frame: ConsoleFrame): string | undefined {
  const data = recordOf(frame.data);
  return frame.runId?.trim() || textValue(data.run_id) || textValue(recordOf(data.identity).run_id) || undefined;
}

/** The interaction (turn) a frame belongs to, from the frame or its payload. */
export function frameInteractionId(frame: ConsoleFrame): string | undefined {
  const data = recordOf(frame.data);
  return frame.interactionId?.trim() || textValue(data.interaction_id) || textValue(recordOf(data.identity).interaction_id) || undefined;
}

/** The comms blocks of a notice frame (or of a saved message carrying one). */
function commsBlocks(data: Data): Data[] {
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

/** JSON texts a tool result carries (its result string and text blocks). */
function resultTexts(data: Data): string[] {
  const texts: string[] = [];
  for (const candidate of [data.result, data.content]) {
    if (typeof candidate === "string") texts.push(candidate);
    else if (Array.isArray(candidate)) {
      for (const block of candidate) {
        const text = textValue(recordOf(block).text);
        if (text) texts.push(text);
      }
    }
  }
  return texts;
}

function parseJson(text: string): Data | null {
  const trimmed = text.trim();
  if (!trimmed.startsWith("{")) return null;
  try {
    return recordOf(JSON.parse(trimmed));
  } catch {
    return null;
  }
}

function isSendResult(frame: ConsoleFrame): boolean {
  if (frame.event !== "tool_result_received" && frame.event !== "tool_execution_completed") return false;
  const data = recordOf(frame.data);
  return PEER_TOOLS.has(textValue(data.name) || textValue(data.tool_name));
}

/** What a send's result says, per sender and call: the envelope id its
 * receipt names (the id the recipient's notice carries as its delivery id),
 * and the sends whose result refused them (nothing was sent). */
function learnSendResults(frames: readonly ConsoleFrame[]): { envelopes: Map<string, string>; refused: Set<string> } {
  const envelopes = new Map<string, string>();
  const refused = new Set<string>();
  for (const frame of frames) {
    if (!isSendResult(frame)) continue;
    const data = recordOf(frame.data);
    const callId = textValue(data.id) || textValue(data.tool_call_id);
    const agent = frameAgent(frame);
    if (!callId || !agent) continue;
    const key = `${agent}\u0000${callId}`;
    if (data.is_error === true) refused.add(key);
    for (const text of resultTexts(data)) {
      const parsed = parseJson(text);
      if (parsed && "error" in parsed && !("receipt" in parsed)) refused.add(key);
      if (!text.includes("envelope_id")) continue;
      const envelope = textValue(recordOf(parsed?.receipt).envelope_id) || textValue(parsed?.envelope_id);
      if (envelope) {
        envelopes.set(key, envelope);
        break;
      }
    }
  }
  return { envelopes, refused };
}

/** A message's words, compared across its two ends: no envelope line, no
 * case, no spacing. */
function messageWords(value: string | undefined): string {
  return (value ?? "")
    .replace(/^\s*(?:Peer\s+(?:message|request|response)\s+from\s+[^:\n]+:|\[COMMS\s+\w+\s+from\s+[^\]]+\])\s*/i, "")
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, " ")
    .trim()
    .slice(0, 100);
}

interface MessageEnd {
  /** "send": the sender's call or outgoing notice; "receive": the recipient's notice. */
  end: "send" | "receive";
  sender: string | null;
  recipient: string;
  /** The envelope both ends name, when known. */
  envelope: string;
  words: string;
  /** The send's result refused it: nothing reached the recipient. */
  refused?: boolean;
}

function messageEndOf(
  frame: ConsoleFrame,
  classified: ClassifiedFrame,
  envelopes: ReadonlyMap<string, string>,
  refused: ReadonlySet<string>,
): MessageEnd | null {
  if (classified.family !== "message") return null;
  const data = recordOf(frame.data);
  if (frame.event === "system_notice") {
    const block = commsBlocks(data).find((candidate) => {
      const kind = textValue(candidate.kind);
      return kind !== "lifecycle" && kind !== "response_progress";
    });
    if (!block) return null;
    const outgoing = textValue(block.direction) === "outgoing";
    return {
      end: outgoing ? "send" : "receive",
      sender: classified.actor,
      recipient: classified.target ?? "",
      envelope: outgoing ? "" : textValue(block.delivery_id),
      words: messageWords(classified.snippet),
    };
  }
  const agent = frameAgent(frame);
  const callId = textValue(data.id) || textValue(data.tool_call_id);
  return {
    end: "send",
    sender: agent,
    // The classifier names the recipient through the directory (comms peer
    // ids included); the other end's notice names it otherwise.
    recipient: classified.target ?? "",
    envelope: agent && callId ? envelopes.get(`${agent}\u0000${callId}`) ?? "" : "",
    words: messageWords(classified.snippet),
    ...(agent && callId && refused.has(`${agent}\u0000${callId}`) ? { refused: true } : {}),
  };
}

/** The sentence with a message's recipient named where the classifier could
 * only say "a peer". */
function withRecipient(segments: FrameSegment[], recipient: string | undefined): FrameSegment[] {
  if (!recipient) return segments;
  const index = segments.lastIndexOf("a peer");
  if (index < 0) return segments;
  const next = segments.slice();
  next[index] = { agent: recipient };
  return next;
}

/** A copy's rank as the one a row shows: a first-hand copy before a
 * second-hand one (a member's own kickoff record before a peer's notice of
 * it), live and sent copies before saved history copies, a message's sending
 * end before its receiving end. */
function copyRank(frame: ConsoleFrame, classified: ClassifiedFrame, end: MessageEnd | null): number {
  let rank = 0;
  if (classified.secondHand) rank += 1;
  if (frame.sourceKind === "session_history") rank += 2;
  if (end?.end === "receive") rank += 4;
  return rank;
}

const SEVERITY_ORDER: Readonly<Record<FrameSeverity, number>> = { info: 0, warn: 1, crit: 2 };

interface Building extends ActivityEntry {
  message: MessageEnd | null;
  rank: number;
}

function plainEntry(
  frame: ConsoleFrame,
  classified: ClassifiedFrame,
  atMs: number,
  message: MessageEnd | null,
): ActivityEntry {
  const interactionId = frameInteractionId(frame);
  const runId = frameRunId(frame);
  const target = message ? message.recipient || classified.target : classified.target;
  return {
    key: message?.envelope ? `message:${message.envelope}` : classified.eventKey,
    rowKey: consoleFrameRowKey(frame),
    frame,
    frames: [frame],
    atMs,
    classified,
    family: classified.family,
    familyWord: classified.familyWord,
    severity: classified.severity,
    tone: classified.tone,
    title: classified.title,
    segments: withRecipient(classified.segments, target),
    ...(classified.snippet ? { snippet: classified.snippet } : {}),
    actor: message ? message.sender ?? classified.actor : classified.actor,
    ...(target ? { target } : {}),
    ...(classified.span ? { span: classified.span } : {}),
    ...(classified.durationMs !== undefined ? { durationMs: classified.durationMs } : {}),
    ...(interactionId ? { interactionId } : {}),
    ...(runId ? { runId } : {}),
    ...(message?.refused ? { refused: true } : {}),
  };
}

/** Fold another copy of the same event into an entry. */
function merge(into: Building, other: Building): void {
  if (!into.frames.some((frame) => consoleFrameRowKey(frame) === other.rowKey)) {
    into.frames.push(...other.frames);
    into.frames.sort((a, b) => (a.timestampMs ?? 0) - (b.timestampMs ?? 0));
  }
  const target = into.target || other.target;
  const keepOther = other.rank < into.rank;
  if (keepOther) {
    const keepActor = into.actor ?? other.actor;
    into.frame = other.frame;
    into.rowKey = other.rowKey;
    into.classified = other.classified;
    into.family = other.family;
    into.familyWord = other.familyWord;
    into.title = other.title;
    into.segments = other.segments;
    into.snippet = other.snippet ?? into.snippet;
    into.span = other.span ?? into.span;
    into.interactionId = other.interactionId ?? into.interactionId;
    into.runId = other.runId ?? into.runId;
    into.rank = other.rank;
    into.message = other.message ?? into.message;
    into.actor = other.actor ?? keepActor;
  } else {
    into.snippet = into.snippet ?? other.snippet;
    into.interactionId = into.interactionId ?? other.interactionId;
    into.runId = into.runId ?? other.runId;
    into.actor = into.actor ?? other.actor;
  }
  if (target) into.target = target;
  if (other.refused) into.refused = true;
  into.segments = withRecipient(into.segments, into.target);
  if (other.durationMs !== undefined && into.durationMs === undefined) into.durationMs = other.durationMs;
  if (SEVERITY_ORDER[other.severity] > SEVERITY_ORDER[into.severity]) {
    into.severity = other.severity;
    into.tone = other.tone;
  }
  into.atMs = Math.min(into.atMs, other.atMs);
}

export interface BuildActivityOptions {
  directory?: AgentDirectory;
  /** Keep plumbing frames (snapshots, deltas): Logs' "Show internal events". */
  includeInternal?: boolean;
}

/**
 * One entry per logical event, newest first. Frames without a time are
 * left out (nothing can place them). The two ends of a message merge by the
 * envelope id the send's receipt and the recipient's notice share, or, when
 * the receipt is not loaded, by sender and words within two minutes. Names
 * (a send's recipient by its comms peer id) resolve through `directory`.
 */
export function buildActivityEntries(frames: readonly ConsoleFrame[], options: BuildActivityOptions = {}): ActivityEntry[] {
  const { envelopes, refused } = learnSendResults(frames);
  const byKey = new Map<string, Building>();
  const unlinkedMessages = new Map<string, Building[]>();
  for (const frame of frames) {
    const atMs = frame.timestampMs;
    if (typeof atMs !== "number" || !Number.isFinite(atMs)) continue;
    const classified = activityClassification(frame, options.directory);
    if (classified.internal && !options.includeInternal) continue;
    const message = messageEndOf(frame, classified, envelopes, refused);
    const candidate = Object.assign(plainEntry(frame, classified, atMs, message), {
      message, rank: copyRank(frame, classified, message),
    });
    const known = byKey.get(candidate.key);
    if (known) {
      merge(known, candidate);
      continue;
    }
    if (message && message.sender && message.words) {
      // The other end of this message, when no envelope ties them: the same
      // sender and words, stamped close together, from the other side.
      const wordsKey = `${message.sender}\u0000${message.words}`;
      const twins = unlinkedMessages.get(wordsKey) ?? [];
      const twin = twins.find((other) => other.message && other.message.end !== message.end
        && Math.abs(other.atMs - atMs) <= MESSAGE_TWIN_MS
        && (!other.message.envelope || !message.envelope || other.message.envelope === message.envelope));
      if (twin) {
        merge(twin, candidate);
        if (message.envelope && !byKey.has(`message:${message.envelope}`)) byKey.set(`message:${message.envelope}`, twin);
        continue;
      }
      twins.push(candidate);
      unlinkedMessages.set(wordsKey, twins);
    }
    byKey.set(candidate.key, candidate);
  }
  const seen = new Set<Building>();
  const entries: ActivityEntry[] = [];
  for (const entry of byKey.values()) {
    if (seen.has(entry)) continue;
    seen.add(entry);
    entries.push(finish(entry));
  }
  return entries.sort(activityOrder);
}

interface PreparedEvent {
  frame: ConsoleFrame;
  key: string;
  // A message can match a receipt, a delivery or a frame under another key.
  related: boolean;
  classified: ClassifiedFrame;
  sender?: ReturnType<typeof turnSender>;
  entry?: ActivityEntry;
}

// The ledger has already classified most history without a directory.
// Reuse those snippets and spans only for events whose keys and words do
// not resolve names. Failures can use an agent's possessive display name.
function activityClassification(frame: ConsoleFrame, directory?: AgentDirectory) {
  switch (frame.event) {
    case "interaction_started":
    case "interaction_complete":
    case "run_started":
    case "run_completed":
    case "turn_started":
    case "turn_completed":
    case "tool_execution_started":
      return classifyFrame(frame);
    case "tool_execution_completed":
    case "tool_result_received":
      if (recordOf(frame.data).is_error !== true) return classifyFrame(frame);
  }
  return classifyFrame(frame, directory);
}

function sourceKey(frame: ConsoleFrame) {
  return frame.id ? `${frame.id}\u0000${frame.event}` : consoleFrameRowKey(frame);
}

/** An agent log can grow in the middle of the combined history, while
 * the live stream grows at the front. Only reuse a previous result if
 * every old frame is present, in the same order and by reference. */
function additions(previous: readonly ConsoleFrame[], next: readonly ConsoleFrame[], limit = 128) {
  if (next.length < previous.length || next.length > previous.length + limit) return null;
  const added: ConsoleFrame[] = [];
  if (previous !== next) {
    let i = 0;
    for (const frame of next) {
      if (frame === previous[i]) i++;
      else if (added.length < next.length - previous.length) added.push(frame);
      else return null;
    }
  }
  return added;
}

const NO_FRAMES: readonly ConsoleFrame[] = [];

/** One projection per panel and directory. Keep unchanged event objects
 * (and their search text) across live updates. Messages, receipts and
 * duplicate logical events still use the ordinary resolver together, in
 * their original order. Never mutate a published list or entry. */
export function createActivityProjection(options: BuildActivityOptions = {}, visible?: (frame: ConsoleFrame) => boolean) {
  let cache = new WeakMap<ConsoleFrame, PreparedEvent | null>();
  // A page containing messages or corrections needs an ordered merge.
  // Reuse the source keys of unchanged frames across those rebuilds.
  let sourceKeys = new WeakMap<ConsoleFrame, string>();
  function keyOf(frame: ConsoleFrame) {
    const cached = sourceKeys.get(frame);
    if (cached !== undefined) return cached;
    const key = sourceKey(frame);
    sourceKeys.set(frame, key);
    return key;
  }
  let related: ConsoleFrame[] = [];
  let replacedCopies = false;
  let resolved: ActivityEntry[] = [];
  let last: { live: readonly ConsoleFrame[]; history: readonly ConsoleFrame[]; entries: ActivityEntry[] } | undefined;
  // Copies in source order. A null group may interact with other keys
  // (envelope IDs and peer messages), so it cannot be edited in isolation.
  const keys = new Map<string, PreparedEvent | PreparedEvent[] | null>();
  let seen = new Map<string, ConsoleFrame>();
  const inputs: PreparedEvent[] = [];
  let senderVersion = turnSenderVersion();

  function prepare(frame: ConsoleFrame) {
    const known = cache.get(frame);
    if (known !== undefined && (!known?.sender || known.sender === turnSender(recordOf(frame.data)))) return known;
    if (visible && !visible(frame)) return null;
    const receipt = isSendResult(frame);
    if (!receipt && !Number.isFinite(frame.timestampMs)) return null;
    const classified = activityClassification(frame, options.directory);
    // Even a result hidden as internal can alter a visible send.
    if (!receipt && classified.internal && !options.includeInternal) {
      cache.set(frame, null);
      return null;
    }
    const key = classified.eventKey;
    const event: PreparedEvent = {
      frame, key, classified,
      sender: frame.event === "user_input" ? turnSender(recordOf(frame.data)) : undefined,
      related: receipt || classified.family === "message" || key.startsWith("message:"),
    };
    cache.set(frame, event);
    return event;
  }

  function single(event: PreparedEvent) {
    return event.entry ??= plainEntry(event.frame, event.classified, event.frame.timestampMs!, null);
  }

  // Once the live buffer fills, each new frame displaces an old one.
  // Its log usually still holds that exact object. Moving it to the
  // history part of the merge is harmless only for independent rows.
  function rollover(previous: readonly ConsoleFrame[], next: readonly ConsoleFrame[], history: readonly ConsoleFrame[]) {
    const count = previous.length && next.indexOf(previous[0]);
    if (count < 1 || count > 128 || next.length < previous.length) return null;
    const kept = next.length - count;
    if (kept >= previous.length) return null;
    for (let i = 0; i < kept; i++) if (previous[i] !== next[count + i]) return null;

    const moved = new Map<string, ConsoleFrame>();
    for (let i = kept; i < previous.length; i++) {
      const frame = previous[i];
      const event = prepare(frame);
      if (!frame.id || moved.has(frame.id) || (event && keys.get(event.key) !== event)) return null;
      moved.set(frame.id, frame);
    }
    const found = new Set<string>();
    for (const source of [next, history]) {
      for (const frame of source) {
        const old = moved.get(frame.id);
        if (!old) continue;
        if (old !== frame) return null;
        found.add(frame.id);
      }
    }
    return found.size === moved.size ? next.slice(0, count) : null;
  }

  function append(previous: ActivityEntry[], live: ConsoleFrame[], history: ConsoleFrame[], prepended: boolean,
    allHistory: readonly ConsoleFrame[]) {
    const fresh = new Map<string, PreparedEvent>();
    const added = indexSources([live, history]);
    const replace = new Set<string>();
    // Only plain history insertions with unique sources preserve source order.
    // A live replacement can have changed a group outside the last resolver.
    const canResolvePage = !live.length && history.length > 128 && !replacedCopies
      && last && seen.size === last.live.length + last.history.length && added.size === history.length;
    let group: Set<ConsoleFrame> | undefined;
    for (const [key, frame] of added) {
      if (seen.has(key)) return null;
      const event = prepare(frame);
      if (!event) continue;
      if (fresh.has(event.key)) return null;
      if (event.related) {
        if (!canResolvePage || keys.has(event.key)) return null;
        (group ??= new Set(related)).add(frame);
      }
      if (keys.has(event.key)) {
        // A live copy ahead of saved history can change the winning
        // text or timestamp. Other insertion orders and receipts
        // go through the full ordered resolver.
        if (!prepended || !keys.get(event.key) || !live.some(item => sourceKey(item) === key)) return null;
        replace.add(event.key);
      }
      fresh.set(event.key, event);
    }
    for (const [key, frame] of added) seen.set(key, frame);
    if (!fresh.size) return previous;
    if (replace.size) replacedCopies = true;
    const rows: ActivityEntry[] = [];
    for (const event of fresh.values()) {
      if (event.sender) inputs.push(event);
      if (event.related) {
        keys.set(event.key, null);
        continue;
      }
      const old = keys.get(event.key);
      if (old) {
        const copies = Array.isArray(old) ? [event, ...old] : [event, old];
        rows.push(...buildActivityEntries(copies.map(copy => copy.frame), options));
        keys.set(event.key, copies);
      } else {
        rows.push(single(event));
        keys.set(event.key, event);
      }
    }
    if (group) {
      // A receipt can change an earlier row. Resolve all linked frames again
      // in source order but keep the unrelated events and both indexes.
      const together: ConsoleFrame[] = [];
      for (const source of [last!.live, allHistory]) {
        for (const frame of source) if (group.has(frame)) together.push(frame);
      }
      for (const row of resolved) replace.add(row.key);
      related = together;
      resolved = buildActivityEntries(together, options);
      for (const row of resolved) rows.push(row);
    }
    rows.sort(activityOrder);
    const rest = replace.size ? previous.filter(row => !replace.has(row.key)) : previous;
    if (!rows.length) return rest;
    if (!rest.length || activityOrder(rows[rows.length - 1], rest[0]) < 0) return rows.concat(rest);
    return rest.concat(rows).sort(activityOrder);
  }

  return (live: readonly ConsoleFrame[], history: readonly ConsoleFrame[] = NO_FRAMES) => {
    // A late caller identity can change "An operator" into "You".
    let changedSender = false;
    if (senderVersion !== turnSenderVersion()) {
      senderVersion = turnSenderVersion();
      for (const event of inputs) {
        if (event.sender !== turnSender(recordOf(event.frame.data))) {
          cache.delete(event.frame);
          changedSender = true;
        }
      }
    }
    if (last && !changedSender) {
      const first = additions(last.live, live) ?? rollover(last.live, live, history);
      // Today and Logs can receive four 1,000-frame history pages together.
      // Let independent pages reuse the index just like small live updates.
      const limit = last.history.length ? 4_000 : 128;
      const second = first && additions(last.history, history, limit);
      const entries = first && second && append(last.entries, first, second,
        first.every((frame, i) => frame === live[i]), history);
      if (entries) {
        last = { live, history, entries };
        return entries;
      }
    }

    const events: PreparedEvent[] = [];
    keys.clear();
    replacedCopies = false;
    // Other panels may keep old logs alive. Once history is cleared,
    // release both caches while preserving unchanged live entries.
    if (last?.history.length && !history.length) {
      const kept = new WeakMap<ConsoleFrame, PreparedEvent | null>();
      for (const frame of live) {
        const event = cache.get(frame);
        if (event !== undefined) kept.set(frame, event);
      }
      cache = kept;
      sourceKeys = new WeakMap();
    }
    seen = indexSources([live, history], last?.history.length && history.length ? keyOf : sourceKey);
    inputs.length = 0;
    for (const frame of seen.values()) {
      const event = prepare(frame);
      if (!event) continue;
      if (event.sender) inputs.push(event);
      events.push(event);
      const old = keys.get(event.key);
      if (event.related || old === null) keys.set(event.key, null);
      else if (Array.isArray(old)) old.push(event);
      else keys.set(event.key, old ? [old, event] : event);
    }

    const entries: ActivityEntry[] = [];
    const together: ConsoleFrame[] = [];
    for (const event of events) {
      if (keys.get(event.key) !== event) together.push(event.frame);
      else entries.push(single(event));
    }
    if (changedSender || related.length !== together.length || together.some((frame, i) => frame !== related[i])) {
      related = together;
      resolved = buildActivityEntries(related, options);
    }
    for (const row of resolved) entries.push(row);
    entries.sort(activityOrder);
    last = { live, history, entries };
    return entries;
  };
}

function finish(entry: Building): ActivityEntry {
  const { message: _message, rank: _rank, ...plain } = entry;
  return plain;
}

function activityOrder(a: ActivityEntry, b: ActivityEntry) {
  return b.atMs - a.atMs || (a.key < b.key ? -1 : a.key > b.key ? 1 : 0);
}

/**
 * Every frame of the given sources, once: a frame two sources share (the
 * live buffer and an agent's log hold the same object) or one delivered
 * twice keeps its newest version.
 */
export function mergeFrameSources(...sources: ReadonlyArray<readonly ConsoleFrame[] | null | undefined>): ConsoleFrame[] {
  return [...indexSources(sources).values()];
}

function indexSources(sources: ReadonlyArray<readonly ConsoleFrame[] | null | undefined>, keyOf = sourceKey) {
  const byKey = new Map<string, ConsoleFrame>();
  for (const source of sources) {
    for (const frame of source ?? []) {
      const key = keyOf(frame);
      const held = byKey.get(key);
      if (!held || (frame.frameVersion ?? 0) > (held.frameVersion ?? 0)
        || ((frame.frameVersion ?? 0) === (held.frameVersion ?? 0) && (frame.updatedAtMs ?? 0) > (held.updatedAtMs ?? 0))) {
        byKey.set(key, frame);
      }
    }
  }
  return byKey;
}

/** The sentence in words, agents named by `nameOf` ("System" for none). */
export function entrySentence(entry: Pick<ActivityEntry, "segments">, nameOf: (agent: string) => string): string {
  return frameSentence(entry, nameOf);
}

/** A display-name function over a directory. */
export function agentNamer(directory: AgentDirectory = EMPTY_AGENT_DIRECTORY): (agent: string) => string {
  return (agent) => agentDisplayName(agent, directory) || agent;
}

/** Build search text only after a search starts. Each panel keeps its own
 * directory and only indexes the text it is allowed to display. */
export function createEntrySearch(nameOf: (agent: string) => string, detail?: (frame: ConsoleFrame) => string) {
  const cache = new WeakMap<ActivityEntry, string>();
  return (entry: ActivityEntry, needle: string) => {
    let text = cache.get(entry);
    if (text === undefined) {
      text = [
        entrySentence(entry, nameOf),
        entry.snippet,
        entry.title,
        entry.familyWord,
        entry.frame.event,
        detail?.(entry.frame),
      ].join("\n").toLowerCase();
      cache.set(entry, text);
    }
    return text.includes(needle);
  };
}

/** Whether a frame is worth a problem mark: a warning or a failure. */
export function isProblem(entry: Pick<ActivityEntry, "severity">): boolean {
  return entry.severity !== "info";
}

/** The stronger of two severities. */
export function strongerSeverity(a: FrameSeverity, b: FrameSeverity): FrameSeverity {
  return SEVERITY_ORDER[a] >= SEVERITY_ORDER[b] ? a : b;
}

/** A severity as the tone of its mark. */
export function severityTone(severity: FrameSeverity): Tone {
  return severity === "crit" ? "crit" : severity === "warn" ? "warn" : "neutral";
}
