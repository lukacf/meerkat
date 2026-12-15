// One agent's visible timeline. Retain only counts and times in the result.
// The caller supplies frames already scoped to the audience and mob.
import type { ConsoleFrame } from "../types";

export type CoordinationCoverage = "complete" | "partial" | "unavailable";
export type CoordinationClass = "coordination" | "other" | "mixed" | "unattributed";

export interface CoordinationTrendInput {
  identity: string;
  frames: readonly ConsoleFrame[];
  /** Adjacent half-open intervals [fromMs, splitMs) and [splitMs, untilMs). */
  fromMs: number;
  splitMs: number;
  untilMs: number;
  /** Only a history reader can attest complete coverage. */
  previousCoverage?: CoordinationCoverage;
  currentCoverage?: CoordinationCoverage;
  /** Additional observations already scoped to this visible member. */
  instructionMarkers?: readonly number[];
}

export interface CoordinationInterval {
  fromMs: number;
  untilMs: number;
  coverage: CoordinationCoverage;
  total: number;
  coordination: number;
  other: number;
  mixed: number;
  unattributed: number;
  /** Coordination-only calls divided by all observed calls. */
  share: number | null;
  events: number;
  turns: number;
  lastActivityMs: number | null;
  possibleStall: boolean;
  instructionMarkers: number[];
  durationMs: number | null;
  durationCalls: number;
  tokens: number | null;
  tokenTurns: number;
  costUsd: number | null;
  costTurns: number;
}

export interface CoordinationTrend {
  identity: string;
  previous: CoordinationInterval;
  current: CoordinationInterval;
}

// Exact public tool names from the built-in comms surface, mob agent tools,
// identity family and WorkGraph (including order and register tools). Do not
// inspect commands, arguments, output text or a user tool's name fragments.
const COORDINATION = new Set([
  "send_message", "reply_to_peer", "send_request", "send_response", "peers",
  "acknowledge_arrival", "send_status", "delegate", "fork_off", "conclude_objective",
  "mob_create", "mob_destroy", "mob_spawn_member", "mob_retire_member", "mob_check_member",
  "mob_member_inbox", "mob_member_input_cause", "mob_member_load", "mob_list_members", "mob_list",
  "mob_wire", "mob_unwire", "mob_lifecycle", "mob_events", "mob_respawn", "mob_force_cancel",
  "mob_member_status", "mob_wait_ready", "mob_wait_kickoff", "mob_flow_status", "mob_cancel_flow",
  "identity_create", "identity_update", "identity_archive", "identity_unarchive",
  "identity_remove", "identity_list", "identity_get", "identity_directory",
  "workgraph_create", "workgraph_get", "workgraph_list", "workgraph_ready",
  "workgraph_snapshot", "workgraph_events", "workgraph_claim", "workgraph_release",
  "workgraph_update", "workgraph_policy_escalate", "workgraph_block", "workgraph_close",
  "workgraph_link", "workgraph_add_evidence", "workgraph_attention_reassign",
  "workgraph_wait", "workgraph_wait_status",
  "workgraph_order_offer", "workgraph_order_accept", "workgraph_order_decline",
  "workgraph_order_withdraw", "workgraph_order_close", "workgraph_order_sever",
  "workgraph_order_get", "workgraph_order_list", "workgraph_order_pending",
  "workgraph_register_open", "workgraph_register_delegate", "workgraph_register_name",
  "workgraph_register_bind_decider", "workgraph_register_propose", "workgraph_register_answer",
  "workgraph_register_rule", "workgraph_register_take_over", "workgraph_register_succession",
  "workgraph_register_read",
]);
const OTHER = new Set([
  "shell", "shell_job_status", "shell_jobs", "shell_job_cancel", "monitor_start",
  "datetime", "apply_patch", "view_image", "generate_image", "blob_save_file",
  "blob_load_file", "blob_inspect", "no_action", "web_search",
  "task_create", "task_update", "task_get", "task_list",
]);

export function classifyCoordinationTool(name: unknown): CoordinationClass {
  if (typeof name !== "string") return "unattributed";
  if (COORDINATION.has(name)) return "coordination";
  if (OTHER.has(name)) return "other";
  // Coordinating participants and running their work are bundled together.
  if (name === "council" || name === "mob_run_flow") return "mixed";
  return "unattributed";
}

const START = new Set(["tool_call_requested", "tool_call", "tool_execution_started"]);
const END = new Set(["tool_execution_completed", "tool_execution_timed_out", "tool_result_received"]);
const RUN_START = new Set(["interaction_started", "run_started"]);
const RUN_END = new Set([
  "interaction_complete", "interaction_failed", "run_completed", "run_failed", "run_cancelled", "run_canceled",
]);
const QUIET_MS = 5 * 60_000;

type Data = Record<string, unknown>;
function object(value: unknown): Data {
  return value && typeof value === "object" && !Array.isArray(value) ? value as Data : {};
}

function text(value: unknown): string {
  return typeof value === "string" && value.trim() ? value : "";
}

function count(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

function interval(fromMs: number, untilMs: number, coverage: CoordinationCoverage = "partial"): CoordinationInterval {
  return {
    fromMs, untilMs, coverage, total: 0, coordination: 0, other: 0, mixed: 0, unattributed: 0,
    share: null, events: 0, turns: 0, lastActivityMs: null, possibleStall: false,
    instructionMarkers: [], durationMs: null, durationCalls: 0, tokens: null, tokenTurns: 0,
    // Neither Core's turn_usage nor the Console tool completion carries a measured price.
    costUsd: null, costTurns: 0,
  };
}

function gap(row: CoordinationInterval): void {
  if (row.coverage === "complete") row.coverage = "partial";
}

interface Call {
  start?: number;
  end?: number;
  kind?: CoordinationClass;
  duration?: number | null;
}

function observeTool(call: Call, event: string, at: number, data: Data): void {
  const edge = START.has(event) ? "start" : "end";
  call[edge] = Math.min(call[edge] ?? at, at);
  // Session-history results often carry only the ID. A missing name adds
  // no evidence against a named request. Conflicting observations cannot
  // contribute a coordination-only call.
  for (const name of [data.name, data.tool_name]) {
    if (!text(name)) continue;
    const kind = classifyCoordinationTool(name);
    if (!call.kind) call.kind = kind;
    else if (call.kind !== kind) {
      call.kind = call.kind === "unattributed" || kind === "unattributed" ? "unattributed" : "mixed";
    }
  }
  if (event === "tool_execution_completed" && count(data.duration_ms)) {
    call.duration = call.duration === undefined || call.duration === data.duration_ms ? data.duration_ms : null;
  }
}

function completedTurn(row: CoordinationInterval, data: Data): void {
  row.turns++;
  const usage = object(data.usage);
  const accounting = object(usage.accounting);
  const presented = accounting.presented_tokens;
  // Presented input includes cached input under the provider's convention.
  // Input alone can omit cache hits. Reasoning is already part of output.
  if (!count(usage.input_tokens) || !count(usage.output_tokens) || !count(presented)
    || !["provider", "model", "convention", "aggregation"].every(key => typeof accounting[key] === "string")
    || !["cache_creation_tokens", "cache_read_tokens", "reasoning_tokens"].every(key => usage[key] == null || count(usage[key]))) return;
  const sum = (row.tokens ?? 0) + presented + usage.output_tokens;
  if (!count(sum)) return;
  row.tokens = sum;
  row.tokenTurns++;
}

function possibleStall(row: CoordinationInterval, open: Set<string>, last: number | null): void {
  // Only an observed open run and a sustained gap in that agent's activity
  // qualify. A missing end, quiet tool or incomplete stream can look alike.
  row.possibleStall = row.coverage !== "unavailable" && open.size > 0
    && last !== null && row.untilMs - last >= QUIET_MS;
}

export function coordinationTrend(input: CoordinationTrendInput): CoordinationTrend {
  const { identity, fromMs, splitMs, untilMs } = input;
  const previous = interval(fromMs, splitMs, input.previousCoverage);
  const current = interval(splitMs, untilMs, input.currentCoverage);
  const result = { identity, previous, current };
  if (!text(identity) || identity === "_system" || !(fromMs < splitMs && splitMs < untilMs)
    || ![fromMs, splitMs, untilMs].every(Number.isFinite)) {
    previous.coverage = current.coverage = "unavailable";
    return result;
  }
  const at = (time: number) => time < splitMs ? previous : current;
  const frames = new Map<string, ConsoleFrame>();
  let runtime: string | undefined;
  let mob: string | undefined;
  for (const frame of input.frames) {
    if (frame.identity !== identity) continue;
    if (!count(frame.timestampMs)) {
      gap(previous);
      gap(current);
      continue;
    }
    if (frame.timestampMs >= untilMs || (frame.timestampMs >= fromMs && at(frame.timestampMs).coverage === "unavailable")) continue;
    // A scoped history copy may omit the live feed's runtime or mob.
    // Contradictory scopes cannot describe one agent's timeline.
    if ((runtime && frame.runtimeKey && runtime !== frame.runtimeKey) || (mob && frame.mobId && mob !== frame.mobId)) {
      previous.coverage = current.coverage = "unavailable";
      return result;
    }
    runtime ||= frame.runtimeKey;
    mob ||= frame.mobId;
    if (!text(frame.id)) {
      if (frame.timestampMs >= fromMs) gap(at(frame.timestampMs));
      continue;
    }
    const key = JSON.stringify([frame.sessionId, frame.id]);
    const old = frames.get(key);
    if (!old || (frame.frameVersion ?? 0) > (old.frameVersion ?? 0)) frames.set(key, frame);
  }
  // History can omit the run on a replayed call or give only the
  // interaction for an end. Join these aliases only when unambiguous.
  const byInteraction = new Map<string, string | null>();
  const byTool = new Map<string, string | null>();
  function associate(index: Map<string, string | null>, key: string, run: string) {
    if (key && run) index.set(key, !index.has(key) || index.get(key) === run ? run : null);
  }
  const ordered = [...frames.values()].sort((a, b) => a.timestampMs! - b.timestampMs!).map(frame => {
    const data = object(frame.data);
    const lineage = object(data.identity);
    const scope = frame.sessionId || text(data.session_id) || text(lineage.session_id);
    const run = frame.runId || text(data.run_id) || text(lineage.run_id);
    const interaction = frame.interactionId || text(data.interaction_id) || text(lineage.interaction_id);
    const alias = interaction && JSON.stringify([scope, interaction]);
    associate(byInteraction, alias, run);
    const tool = START.has(frame.event) || END.has(frame.event);
    const id = tool && (text(data.tool_call_id) || text(data.id) || text(data.tool_use_id));
    const callKey = id ? JSON.stringify([scope, id]) : "";
    associate(byTool, callKey, run);
    return { frame, data, scope, run, alias, tool, callKey };
  });
  const calls = new Map<string, Call>();
  const turns = new Set<string>();
  const markers = new Set(input.instructionMarkers);
  const entries = new Set<string>();
  const open = new Set<string>();
  let last: number | null = null;
  let passedSplit = false;
  for (const { frame, data, scope, run, alias, tool, callKey } of ordered) {
    const time = frame.timestampMs!;
    if (!passedSplit && time >= splitMs) {
      possibleStall(previous, open, last);
      passedSplit = true;
    }
    const row = at(time);
    const { event } = frame;
    if (tool) {
      const owner = run || byTool.get(callKey);
      // A request is primary evidence of a call. Never multiply a broken
      // request by counting unjoinable start/result echoes as new calls.
      if (time >= fromMs && (!callKey || owner === null)) gap(row);
      if (owner !== null && (callKey || event === "tool_call_requested")) {
        const key = JSON.stringify([callKey, owner, callKey ? null : frame.id]);
        const call = calls.get(key) ?? {};
        observeTool(call, event, time, data);
        calls.set(key, call);
      }
    }
    // Earlier call edges disambiguate a completion inside the window.
    if (time < fromMs) continue;
    if (event === "stream_truncated" || event === "replay_unavailable") {
      gap(row);
      continue;
    }
    if (event === "turn_completed") {
      // Each tool-loop model call has its own assistant message. One run
      // can contain many such calls. A run_completed usage is cumulative.
      const message = text(data.assistant_message_id);
      const key = JSON.stringify([scope, message || null, message ? null : frame.id]);
      if (turns.has(key)) continue;
      turns.add(key);
      completedTurn(row, data);
    }
    if (event === "operator_instructions_applied" && Array.isArray(data.changes)
      && data.changes.some(change => ["activate", "revoke"].includes(text(object(change).change)))) {
      const key = JSON.stringify([scope, data.entry_sequence ?? frame.id]);
      if (!entries.has(key)) markers.add(time);
      entries.add(key);
    }
    row.events++;
    row.lastActivityMs = last = time;
    if (run || alias) {
      const linked = run || byInteraction.get(alias);
      const key = JSON.stringify([scope, linked, linked ? null : alias]);
      if (RUN_START.has(event)) open.add(key);
      if (RUN_END.has(event)) open.delete(key);
    }
  }
  if (!passedSplit) possibleStall(previous, open, last);
  possibleStall(current, open, last);

  for (const call of calls.values()) {
    const time = call.start ?? call.end;
    if (time === undefined || time < fromMs) continue;
    const row = at(time);
    // A result without a start proves a call, but its original interval
    // is uncertain. Attribute once at first observation and flag the gap.
    if (call.start === undefined) gap(row);
    row.total++;
    row[call.kind ?? "unattributed"]++;
    if (count(call.duration) && count((row.durationMs ?? 0) + call.duration)) {
      row.durationMs = (row.durationMs ?? 0) + call.duration;
      row.durationCalls++;
    }
  }
  for (const marker of [...markers].sort((a, b) => a - b)) {
    if (count(marker) && marker >= fromMs && marker < untilMs && at(marker).coverage !== "unavailable") {
      at(marker).instructionMarkers.push(marker);
    }
  }
  for (const row of [previous, current]) {
    row.share = row.total ? row.coordination / row.total : null;
  }
  return result;
}
