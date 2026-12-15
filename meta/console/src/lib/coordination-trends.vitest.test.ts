import { describe, expect, it } from "vitest";
import type { ConsoleFrame } from "../types";
import { classifyCoordinationTool, coordinationTrend, type CoordinationTrendInput } from "./coordination-trends";

const MIN = 60_000;
const from = MIN;
const split = 11 * MIN;
const until = 21 * MIN;

function frame(id: string, event: string, timestampMs: number, data: unknown = {}, extra: Partial<ConsoleFrame> = {}): ConsoleFrame {
  return { id, event, identity: "scout", timestampMs, data, sessionId: "s", ...extra };
}

function trend(frames: ConsoleFrame[], extra: Partial<CoordinationTrendInput> = {}) {
  return coordinationTrend({
    identity: "scout", fromMs: from, splitMs: split, untilMs: until,
    previousCoverage: "complete", currentCoverage: "complete", frames, ...extra,
  });
}

describe("coordination tool classification", () => {
  it("uses registered names, never fragments, arguments or near matches", () => {
    for (const name of [
      "send_message", "reply_to_peer", "send_status", "delegate", "mob_member_inbox", "identity_list",
      "workgraph_claim", "workgraph_order_offer", "workgraph_register_answer",
    ]) expect(classifyCoordinationTool(name)).toBe("coordination");
    for (const name of ["council", "mob_run_flow"]) expect(classifyCoordinationTool(name)).toBe("mixed");
    for (const name of ["shell", "view_image", "task_get"]) expect(classifyCoordinationTool(name)).toBe("other");
    for (const name of [
      "workgraph_claim_all", "mob_custom", "send_message_to_user", "Send_Message", " send_message",
      "workgraph_ensure_items", "mob_send_member", "mob_status", "web_fetch",
      "mcp__my_server__send_message", "__proto__", "", null, { name: "send_message" },
    ]) expect(classifyCoordinationTool(name)).toBe("unattributed");
  });
});

describe("coordinationTrend", () => {
  it("counts a call once in its start interval across live, history, result and completion edges", () => {
    const call = { id: "x", name: "send_message" };
    const live = { runId: "run", runtimeKey: "runtime", mobId: "mob" };
    const start = frame("start", "tool_execution_started", split, call, live);
    const done = frame("done", "tool_execution_completed", split + 2, { ...call, duration_ms: 37 }, live);
    const frames = [
      done, start, frame("result", "tool_result_received", split + 3, { tool_call_id: "x" }),
      frame("request", "tool_call_requested", split - 2, call, live),
      frame("history", "tool_call", split - 2, { tool_call_id: "x", tool_name: "send_message" }),
      start, done, frame("echo", "tool_execution_completed", split + 2, { ...call, duration_ms: 37 }),
    ];
    const { previous, current } = trend(frames);
    expect(previous).toMatchObject({ total: 1, coordination: 1, share: 1, durationMs: 37, durationCalls: 1 });
    expect(current).toMatchObject({ total: 0, share: null, events: 0, lastActivityMs: split + 3, durationMs: null });
    expect(frames[0]).toBe(done);
  });

  it("separates reused call IDs by session and run, with ambiguous replay marked partial", () => {
    const request = { id: "a", name: "shell" };
    const { current } = trend([
      frame("a", "tool_call_requested", split, request, { runId: "one" }),
      frame("b", "tool_call_requested", split + 1, request, { runId: "two" }),
      frame("echo", "tool_result_received", split + 2, request),
      frame("a", "tool_call_requested", split + 3, request, { sessionId: "other" }),
    ]);
    expect(current).toMatchObject({ total: 3, share: 0, other: 3, coverage: "partial" });
  });

  it("uses exclusive buckets for conflicting, composite, unknown and unnamed calls", () => {
    const { current } = trend([
      frame("a", "tool_call_requested", split, { id: "x", name: "shell" }),
      frame("b", "tool_execution_started", split, { id: "x", name: "send_message" }),
      frame("c", "tool_call", split, { id: "y", name: "council" }),
      frame("d", "tool_call", split, { id: "z", name: "delegate" }),
      frame("e", "tool_call", split, { id: "w", name: "custom", args: { name: "delegate" } }),
      frame("f", "tool_call", split, { id: "unnamed" }),
      frame("g", "tool_call", split, { id: "old", name: "shell" }, { frameVersion: 2 }),
      frame("g", "tool_call", split, { id: "old", name: "delegate" }, { frameVersion: 1 }),
    ]);
    expect(current).toMatchObject({ total: 6, coordination: 1, mixed: 2, unattributed: 2, other: 1, share: 1 / 6 });
  });

  it("ignores absent and nonmatching subjects and never returns payloads", () => {
    const data = { name: "send_message", id: "x", identity: "scout", args: { text: "sensitive" } };
    const frames = [
      frame("hidden", "tool_call_requested", split, data, { identity: "peer" }),
      frame("unknown", "tool_call_requested", split, data, { identity: undefined }),
      frame("system", "tool_call_requested", split, data, { identity: "_system" }),
      frame("visible", "tool_call_requested", split, { ...data, name: "shell" }),
    ];
    const result = trend(frames);
    expect(result.current).toMatchObject({ total: 1, other: 1, events: 1, share: 0 });
    expect(JSON.stringify(result)).not.toContain("sensitive");
    expect(trend(frames, { identity: "_system" }).current.coverage).toBe("unavailable");
  });

  it("clips half-open intervals, including a completion whose request predates the window", () => {
    const { previous, current } = trend([
      frame("old", "tool_call", from - 1, { id: "old", name: "delegate" }),
      frame("e", "tool_result_received", from, { id: "old" }),
      frame("a", "tool_call", from, { id: "a", name: "shell" }),
      frame("b", "tool_call", split, { id: "b", name: "send_message" }),
      frame("future", "tool_call", until, { id: "future", name: "council" }),
    ]);
    expect(previous).toMatchObject({ total: 1, other: 1, events: 0, coverage: "complete" });
    expect(current).toMatchObject({ total: 1, coordination: 1, events: 0, coverage: "complete" });
  });

  it("preserves earlier call anchors across unavailable coverage and refuses conflicting scopes", () => {
    const call = { id: "old", name: "shell" };
    const start = frame("start", "tool_call", from - 1, call, { runtimeKey: "one" });
    const done = frame("done", "tool_execution_completed", split, call);
    expect(trend([start, done], { previousCoverage: "unavailable" }).current)
      .toMatchObject({ events: 0, total: 0, share: null });
    expect(trend([start, { ...done, runtimeKey: "two" }]).current.coverage).toBe("unavailable");
    expect(trend([{ ...start, mobId: "a" }, { ...done, mobId: "b" }]).current.coverage).toBe("unavailable");
  });

  it("distinguishes gaps, unavailable coverage, empty intervals and missing IDs", () => {
    const { previous, current } = trend([
      frame("gap", "replay_unavailable", from),
      frame("missing", "tool_call_requested", split, { name: "shell" }),
      frame("echo", "tool_execution_started", split, { name: "shell" }),
      frame("orphan", "tool_result_received", split + 1, { id: "new" }),
    ]);
    expect(previous).toMatchObject({ coverage: "partial", total: 0, share: null, events: 0 });
    expect(current).toMatchObject({ coverage: "partial", total: 2, other: 1, unattributed: 1 });
    expect(trend([], { currentCoverage: undefined }).current.coverage).toBe("partial");
    expect(trend([], { splitMs: until }).current.coverage).toBe("unavailable");
    expect(trend([frame("a", "tool_call", split, { id: "a" })], { currentCoverage: "unavailable" }).current)
      .toMatchObject({ coverage: "unavailable", total: 0, share: null, events: 0 });
  });

  it("measures only per-turn tokens and reported tool time, including explicit zeroes", () => {
    const usage = {
      input_tokens: 70, output_tokens: 10, cost_usd: 500,
      accounting: { presented_tokens: 90, provider: "openai", model: "test", convention: "test", aggregation: "test" },
    };
    const turn = { assistant_message_id: "m1", usage };
    const run = { runId: "same", turnId: "same" };
    const { previous, current } = trend([
      frame("none", "turn_completed", from),
      frame("broken", "turn_completed", from + 1, { usage: { ...usage, accounting: { presented_tokens: 90 } } }),
      frame("zero", "tool_execution_completed", from, { id: "zero", duration_ms: 0 }),
      frame("first", "turn_completed", split, turn, run),
      frame("replay", "turn_completed", split, turn, run),
      frame("next", "turn_completed", split, { ...turn, assistant_message_id: "m2" }, run),
      frame("bad", "turn_completed", split, { usage: { ...usage, output_tokens: -1 } }, run),
      frame("done", "run_completed", split, { usage }, run),
      frame("timeout", "tool_execution_timed_out", split, { id: "x", timeout_ms: 10 }),
      frame("bad duration", "tool_execution_completed", split, { id: "y", duration_ms: "0" }),
    ]);
    expect(previous).toMatchObject({ turns: 2, tokenTurns: 0, tokens: null, durationMs: 0, durationCalls: 1 });
    expect(current).toMatchObject({
      turns: 3, tokenTurns: 2, tokens: 200, durationMs: null, durationCalls: 0, costUsd: null, costTurns: 0,
    });
  });

  it("deduplicates observed instruction changes and ignores snapshots without changes", () => {
    const activation = { entry_sequence: 1, kind: "delta", changes: [{ change: "activate" }] };
    const { previous, current } = trend([
      frame("a", "operator_instructions_applied", from, activation),
      frame("echo", "operator_instructions_applied", from + 1, activation),
      frame("empty", "operator_instructions_applied", split, { kind: "snapshot", active: [{ revision: 2 }] }),
      frame("revoke", "operator_instructions_applied", split + 1, { entry_sequence: 2, changes: [{ change: "revoke" }] }),
      frame("other", "operator_instructions_applied", split + 2, activation, { identity: "peer" }),
    ], { instructionMarkers: [until, from - 1, split + 1, split + 3, split] });
    expect(previous.instructionMarkers).toEqual([from]);
    expect(current.instructionMarkers).toEqual([split, split + 1, split + 3]);
  });

  it("counts typed provider invocations once across phases, saved blocks and ordinary tool echoes", () => {
    const search = (id: string, type: string) => ({ id, kind: { kind: "web_search" }, content: { type } });
    const { previous, current } = trend([
      frame("start", "server_tool_content", split - 2, search("x", "response.web_search_call.in_progress")),
      frame("searching", "server_tool_content", split - 1, search("x", "response.web_search_call.searching")),
      frame("end", "server_tool_content", split, search("x", "response.web_search_call.completed")),
      frame("canonical", "server_tool_content", split, search("x", "web_search_call")),
      frame("regular", "tool_call_requested", split, { id: "x", name: "web_search" }),
      frame("use", "server_tool_content", split, search("y", "server_tool_use")),
      frame("result", "server_tool_content", split, search("y", "web_search_tool_result")),
      frame("saved", "text_complete", split + 1, { message: { role: "block_assistant", blocks: [
        { block_type: "server_tool_content", data: search("x", "web_search_call") },
        { block_type: "server_tool_content", data: search("z", "web_search_call") },
        { block_type: "tool_use", data: { id: "q", name: "workgraph_claim" } },
        { block_type: "tool_use", data: { id: "p", name: "send_request" } },
      ] } }, { sourceKind: "session_history" }),
      frame("outgoing", "tool_call_requested", split + 1, { id: "p", name: "send_request" }),
      frame("bare", "tool_execution_completed", split + 2, { id: "q" }),
    ]);
    expect(previous).toMatchObject({ total: 1, other: 1, coordination: 0, share: 0 });
    expect(current).toMatchObject({ total: 4, other: 2, coordination: 2, share: 0.5, durationMs: null });
  });

  it("requires provider call evidence and never infers coordination from provider text or names", () => {
    const server = (id: string, type: string, kind: unknown = { kind: "web_search" }) =>
      frame(id, "server_tool_content", split, { id, kind, content: { type, name: "workgraph_claim" } });
    const { current } = trend([
      server("a", "message_annotations"), server("b", "text_citations"),
      server("c", "grounding_metadata", { kind: "google_search" }),
      server("d", "server_tool_use", { kind: "provider_native", name: "send_message" }),
      server("e", "web_search_call", { kind: "custom" }),
      frame("missing", "server_tool_content", split, { kind: { kind: "web_search" }, content: { type: "web_search_call" } }),
      frame("spoof", "text_complete", split, { message: { role: "block_assistant", blocks: [
        { block_type: "tool_use", data: { id: "secret", name: "send_request" } },
      ] } }),
      { ...server("hidden", "web_search_call"), identity: "peer" },
    ]);
    expect(current).toMatchObject({ total: 1, unattributed: 1, coordination: 0, coverage: "partial" });
  });

  it("prefers the latest correction at equal version even when the session was enriched", () => {
    const old = frame("one", "tool_call_requested", split, { id: "call", name: "shell" },
      { sessionId: undefined, frameVersion: 2, updatedAtMs: split });
    const latest = frame("one", "tool_call_requested", split + 1, { id: "call", name: "send_request" },
      { frameVersion: 2, updatedAtMs: split + 1 });
    for (const frames of [[old, latest], [latest, old]]) {
      expect(trend(frames).current).toMatchObject({ events: 1, total: 1, coordination: 1, lastActivityMs: split + 1 });
    }
  });

  it("counts visible events separately from model liveness and ignores stream housekeeping", () => {
    const start = frame("start", "run_started", split, { run_id: "r" });
    const { current } = trend([
      start, frame("a", "tool_call_requested", split, { name: "shell", id: "x" }, { runId: "r" }),
      frame("b", "tool_call_requested", until - 11, { name: "shell", id: "x" }, { sourceKind: "session_history" }),
      frame("delta", "text_delta", split + 1), frame("thinking", "reasoning_delta", split + 2),
      frame("snapshot", "assistant_history_snapshot", until - 10),
      frame("keep", "keep-alive", until - 9), frame("gap", "stream_lagged", until - 8),
    ]);
    expect(current).toMatchObject({ events: 1, coverage: "partial", lastActivityMs: split + 2, possibleStall: true });
    const done = frame("done", "run_completed", split, { run_id: "r" });
    expect(trend([done, start]).current.possibleStall).toBe(false);
  });

  it("flags only a quiet, observed open run, resolving interaction-only ends and late activity", () => {
    const start = frame("a", "run_started", split - 5 * MIN, {}, { runId: "r", interactionId: "i" });
    const closed = frame("b", "interaction_complete", split + 1, {}, { interactionId: "i" });
    expect(trend([start]).previous.possibleStall).toBe(true);
    expect(trend([start]).current.possibleStall).toBe(true);
    expect(trend([closed, start]).current.possibleStall).toBe(false);
    expect(trend([start, frame("later", "text_delta", until - 5 * MIN + 1)]).current.possibleStall).toBe(false);
    expect(trend([start], { currentCoverage: "unavailable" }).current.possibleStall).toBe(false);
    expect(trend([]).current.possibleStall).toBe(false);
  });
});
