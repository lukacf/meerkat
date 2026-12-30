// One agent's visible timeline. Retain only counts and times in the result.
// The caller supplies frames already scoped to the audience and mob.
import { isNewerFrameVersion } from "../../../packages/console-core/src/timeline-recovery";
import type { ConsoleFrame } from "../types";
import { classifyFrame } from "./frame-classifier";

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
  /** Reference prices applied to observed model turns. No reported bill is inferred. */
  estimate: { lowUsd: number; highUsd: number; turns: number } | null;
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
  "workgraph_update", "workgraph_policy_escalate", "workgraph_block", "workgraph_unblock", "workgraph_close",
  "workgraph_link", "workgraph_add_evidence", "workgraph_attention_reassign",
  "workgraph_wait", "workgraph_wait_status",
  "workgraph_order_offer", "workgraph_order_accept", "workgraph_order_decline",
  "workgraph_order_withdraw", "workgraph_order_close", "workgraph_order_sever",
  "workgraph_order_get", "workgraph_order_list", "workgraph_order_pending",
  "workgraph_register_open", "workgraph_register_delegate", "workgraph_register_name",
  "workgraph_register_bind_decider", "workgraph_register_propose", "workgraph_register_answer",
  "workgraph_register_rule", "workgraph_register_take_over", "workgraph_register_succession",
  "workgraph_register_read", "workgraph_register_revoke", "workgraph_register_spend", "workgraph_register_delete",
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
const STREAM_GAPS = new Set(["stream_truncated", "replay_unavailable", "stream_lagged"]);
const MODEL_ACTIVITY = new Set([
  "turn_started", "turn_completed", "text_delta", "reasoning_delta", "text_complete", "reasoning_complete",
]);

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
    estimate: null,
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

interface ToolObservation {
  id: string;
  edge: "start" | "end";
  kind?: CoordinationClass;
  duration?: number;
}

function combine(a?: CoordinationClass, b?: CoordinationClass): CoordinationClass | undefined {
  if (!a || a === b) return b;
  if (!b) return a;
  return a === "unattributed" || b === "unattributed" ? "unattributed" : "mixed";
}

const SEARCH_CALLS = new Set([
  "server_tool_use", "web_search_call", "response.web_search_call.in_progress", "response.web_search_call.searching",
]);
const SEARCH_RESULTS = new Set([
  "web_search_tool_result", "web_search_result", "response.web_search_call.completed",
]);

// Core's ServerToolContent also carries citations and grounding metadata.
// A typed invocation or result needs a joinable provider ID. A native
// provider tool can have the same name as a local tool without its meaning.
function providerTool(data: Data): ToolObservation | undefined {
  const kind = object(data.kind);
  const type = text(object(data.content).type);
  const id = text(data.id);
  if (kind.kind === "web_search") {
    if (SEARCH_CALLS.has(type)) return { id, edge: "start", kind: "other" };
    if (SEARCH_RESULTS.has(type)) return { id, edge: "end", kind: "other" };
  }
  if (kind.kind === "provider_native" && text(kind.name) && type === "server_tool_use") {
    return { id, edge: "start", kind: "unattributed" };
  }
}

function toolObservations(frame: ConsoleFrame, data: Data): ToolObservation[] {
  const event = frame.event;
  if (START.has(event) || END.has(event)) {
    const id = text(data.tool_call_id) || text(data.id) || text(data.tool_use_id);
    // Saved results can carry only the ID. A missing name adds no
    // evidence against a named request.
    const name = text(data.name);
    const alias = text(data.tool_name);
    return [{
      id, edge: START.has(event) ? "start" : "end",
      kind: combine(name ? classifyCoordinationTool(name) : undefined, alias ? classifyCoordinationTool(alias) : undefined),
      duration: event === "tool_execution_completed" && count(data.duration_ms) ? data.duration_ms : undefined,
    }];
  }
  if (event === "server_tool_content") {
    const tool = providerTool(data);
    return tool ? [tool] : [];
  }
  // Session history includes the committed assistant blocks. A step
  // with text may have no separate request frame for its tools.
  if (frame.sourceKind !== "session_history" || (event !== "text_complete" && event !== "assistant_message")) return [];
  const message = object(data.message);
  if (message.role !== "block_assistant" || !Array.isArray(message.blocks)) return [];
  const tools: ToolObservation[] = [];
  for (const value of message.blocks) {
    const block = object(value);
    const body = object(block.data);
    if (block.block_type === "server_tool_content") {
      const tool = providerTool(body);
      if (tool) tools.push(tool);
    } else if (block.block_type === "tool_use") {
      tools.push({ id: text(body.id), edge: "start", kind: classifyCoordinationTool(body.name) });
    }
  }
  return tools;
}

function observeTool(call: Call, tool: ToolObservation, at: number): void {
  call[tool.edge] = Math.min(call[tool.edge] ?? at, at);
  call.kind = combine(call.kind, tool.kind);
  if (tool.duration !== undefined) {
    call.duration = call.duration === undefined || call.duration === tool.duration ? tool.duration : null;
  }
}

// OpenAI Standard reference prices checked 15 Dec 2026.
// https://developers.openai.com/api/docs/pricing
// https://developers.openai.com/api/docs/guides/prompt-caching
// Integer nanodollars per token. Match exact IDs so a newer model cannot
// silently inherit a rate. Hold the same reference price for both intervals.
const OPENAI_STANDARD = new Map([
  ["gpt-6.3-astra", { input: 8000, cached: 400, output: 40000, shortWrite: 10000, longWrite: 20000 }],
  ["gpt-6.2-sol", { input: 2000, cached: 100, output: 10000, shortWrite: 2500, longWrite: 5000 }],
  ["gpt-6.1-terra", { input: 1000, cached: 50, output: 5000, shortWrite: 1250, longWrite: 2500 }],
  ["gpt-6-luna", { input: 100, cached: 10, output: 500, shortWrite: 125, longWrite: 250 }],
]);

// Claude Standard reference prices checked 21 Dec 2026.
// https://platform.claude.com/docs/en/about-claude/pricing
// https://platform.claude.com/docs/en/build-with-claude/prompt-caching
const CLAUDE_STANDARD = new Map([
  ["claude-fable-5-2", { input: 8000, cached: 200, output: 40000, shortWrite: 10000, longWrite: 16000 }],
  ["claude-opus-5-6", { input: 4000, cached: 200, output: 20000, shortWrite: 5000, longWrite: 8000 }],
  ["claude-opus-5-5", { input: 4000, cached: 200, output: 20000, shortWrite: 5000, longWrite: 8000 }],
  ["claude-sonnet-5-6", { input: 2000, cached: 100, output: 10000, shortWrite: 2500, longWrite: 4000 }],
  ["claude-sonnet-5-5", { input: 2000, cached: 100, output: 10000, shortWrite: 2500, longWrite: 4000 }],
  ["claude-haiku-5-5", { input: 100, cached: 10, output: 500, shortWrite: 125, longWrite: 200 }],
  ["claude-opus-4-8", { input: 5000, cached: 500, output: 25000, shortWrite: 6250, longWrite: 10000 }],
  ["claude-sonnet-4-6", { input: 3000, cached: 300, output: 15000, shortWrite: 3750, longWrite: 6000 }],
]);
const HAIKU_LONG = { input: 500, cached: 50, output: 2500, shortWrite: 625, longWrite: 1000 };

interface TokenCost {
  low: number;
  high: number;
  turns: number;
}

// A price range covers unknown write lifetimes at Standard rates. The
// accounting record determines whether input already includes cache tokens.
function addEstimate(total: TokenCost, usage: Data, accounting: Data): void {
  const { input_tokens: input, output_tokens: output, cache_read_tokens: read, cache_creation_tokens: write } = usage;
  if (!count(input) || !count(output) || !count(read) || !count(write)
    || (count(usage.reasoning_tokens) && usage.reasoning_tokens > output)) return;
  const model = text(accounting.model);
  const presented = accounting.presented_tokens;
  let ordinary: number;
  let price;
  if (accounting.provider === "openai" && accounting.convention === "open_ai_input_includes_cached_subset"
    && accounting.aggregation === "provider_inclusive_input_total") {
    if (presented !== input || input > 272_000 || read + write > input) return;
    ordinary = input - read - write;
    price = OPENAI_STANDARD.get(model);
  } else if (accounting.provider === "anthropic" && accounting.convention === "anthropic_disjoint_input_components"
    && accounting.aggregation === "sum_disjoint_provider_components") {
    if (presented !== input + read + write) return;
    ordinary = input;
    price = model === "claude-haiku-5-5" && presented > 100_000 ? HAIKU_LONG : CLAUDE_STANDARD.get(model);
  } else return;
  if (!price) return;
  const base = ordinary * price.input + read * price.cached + output * price.output;
  const high = total.high + base + write * price.longWrite;
  if (!count(high)) return;
  total.low += base + write * price.shortWrite;
  total.high = high;
  total.turns++;
}

function completedTurn(row: CoordinationInterval, data: Data, cost: TokenCost): void {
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
  addEstimate(cost, usage, accounting);
}

function possibleStall(row: CoordinationInterval, open: Set<string>, last: number | null): void {
  // Only an observed open run and a sustained gap in that agent's activity
  // qualify. A missing end, quiet tool or incomplete stream can look alike.
  row.possibleStall = row.coverage !== "unavailable" && open.size > 0
    && last !== null && row.untilMs - last >= QUIET_MS;
}

function associate(index: Map<string, string | null>, key: string, value: string) {
  if (key && value) index.set(key, !index.has(key) || index.get(key) === value ? value : null);
}

function sessionOf(frame: ConsoleFrame) {
  const data = object(frame.data);
  return frame.sessionId || text(data.session_id) || text(object(data.identity).session_id);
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
  const byFrame = new Map<string, string | null>();
  const visible: ConsoleFrame[] = [];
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
    associate(byFrame, frame.id, sessionOf(frame));
    visible.push(frame);
  }
  // The live frame can precede session enrichment. Resolve it only
  // against an unambiguous session and keep the newest correction.
  const frames = new Map<string, ConsoleFrame>();
  for (const frame of visible) {
    const session = sessionOf(frame) || byFrame.get(frame.id);
    if (session === null) {
      if (frame.timestampMs! >= fromMs) gap(at(frame.timestampMs!));
      continue;
    }
    const key = JSON.stringify([session, frame.id]);
    const old = frames.get(key);
    if (!old || isNewerFrameVersion(frame, old)) frames.set(key, frame);
  }
  // History can omit the run on a replayed call or give only the
  // interaction for an end. Join these aliases only when unambiguous.
  const byInteraction = new Map<string, string | null>();
  const byTool = new Map<string, string | null>();
  // Live history is newest first. A same-millisecond terminal must win.
  const chronological = [...frames.values()].sort((a, b) => a.timestampMs! - b.timestampMs!
    || Number(RUN_END.has(a.event)) - Number(RUN_END.has(b.event)));
  const ordered = chronological.map(frame => {
    const data = object(frame.data);
    const lineage = object(data.identity);
    const scope = sessionOf(frame) || byFrame.get(frame.id) || "";
    const run = frame.runId || text(data.run_id) || text(lineage.run_id);
    const interaction = frame.interactionId || text(data.interaction_id) || text(lineage.interaction_id);
    const alias = interaction && JSON.stringify([scope, interaction]);
    associate(byInteraction, alias, run);
    const tools = toolObservations(frame, data).map(tool => {
      const callKey = tool.id ? JSON.stringify([scope, tool.id]) : "";
      associate(byTool, callKey, run);
      return { tool, callKey };
    });
    return { frame, data, scope, run, alias, tools };
  });
  const visibleEvents = new Set<string>();
  const calls = new Map<string, Call>();
  const turns = new Set<string>();
  const costs = new Map([previous, current].map(row => [row, { low: 0, high: 0, turns: 0 }] as const));
  const markers = new Set(input.instructionMarkers);
  const entries = new Set<string>();
  const open = new Set<string>();
  let last: number | null = null;
  let passedSplit = false;
  for (const { frame, data, scope, run, alias, tools } of ordered) {
    const time = frame.timestampMs!;
    if (!passedSplit && time >= splitMs) {
      possibleStall(previous, open, last);
      passedSplit = true;
    }
    const row = at(time);
    const { event } = frame;
    for (const { tool, callKey } of tools) {
      const owner = run || byTool.get(callKey);
      // A request is primary evidence of a call. Never multiply a broken
      // request by counting unjoinable start/result echoes as new calls.
      if (time >= fromMs && (!callKey || owner === null)) gap(row);
      if (owner !== null && (callKey || event === "tool_call_requested")) {
        const key = JSON.stringify([callKey, owner, callKey ? null : frame.id]);
        const call = calls.get(key) ?? {};
        observeTool(call, tool, time);
        calls.set(key, call);
      }
    }
    // Earlier call edges disambiguate a completion inside the window.
    if (time < fromMs) continue;
    if (STREAM_GAPS.has(event)) {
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
      completedTurn(row, data, costs.get(row)!);
    }
    if (event === "operator_instructions_applied" && Array.isArray(data.changes)
      && data.changes.some(change => ["activate", "revoke"].includes(text(object(change).change)))) {
      const key = JSON.stringify([scope, data.entry_sequence ?? frame.id]);
      if (!entries.has(key)) markers.add(time);
      entries.add(key);
    }
    // Use Today's definition of a visible event. Model fragments and
    // execution edges still show liveness. Snapshots and transport
    // housekeeping cannot make a quiet agent appear active.
    const classified = classifyFrame(frame);
    if (!classified.internal) {
      const owner = run || (tools.length === 1 ? byTool.get(tools[0]!.callKey) : byInteraction.get(alias));
      const eventKey = JSON.stringify([scope, owner, classified.eventKey]);
      if (visibleEvents.has(eventKey)) continue;
      visibleEvents.add(eventKey);
      row.events++;
    }
    if (!classified.internal || tools.length || MODEL_ACTIVITY.has(event) || RUN_START.has(event) || RUN_END.has(event)) {
      row.lastActivityMs = last = time;
    }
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
  for (const [row, cost] of costs) {
    if (cost.turns > 0) {
      row.estimate = { lowUsd: cost.low / 1e9, highUsd: cost.high / 1e9, turns: cost.turns };
    }
    row.share = row.total ? row.coordination / row.total : null;
  }
  return result;
}
