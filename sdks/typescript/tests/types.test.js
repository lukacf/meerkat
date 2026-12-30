/**
 * Conformance tests for Meerkat TypeScript SDK types and events.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { Buffer } from "node:buffer";
import { EventEmitter } from "node:events";
import fs from "node:fs";
import packageJson from "../package.json" with { type: "json" };
import {
  CONTRACT_VERSION,
  MeerkatError,
  CapabilityUnavailableError,
  SessionNotFoundError,
  SkillNotFoundError,
  parseEvent,
  isTextDelta,
  isRunCompleted,
  isExtractionSucceeded,
  isExtractionFailed,
  isTurnCompleted,
  MeerkatClient,
  Mob,
  Session,
  DeferredSession,
  liveWebrtcMediaConstraints,
  parseWorkGraphEventsResponse,
  parseWorkGraphFeedPage,
  parseWorkItem,
  parseWorkItemView,
} from "../dist/index.js";

/**
 * Build an opaque wire `member_ref` token using the same shape the server
 * emits (``base64url({"m": mob_id, "a": agent_identity})``).
 *
 * The TypeScript SDK only forwards `member_ref` opaquely — it never decodes
 * the token — so any non-empty string would satisfy the parser. Mirroring
 * the server-side encoding here keeps fixtures realistic and leaves the
 * door open for future round-trip decode assertions without churn.
 */
function makeMemberRef(mobId, agentIdentity) {
  const payload = JSON.stringify({ m: mobId, a: agentIdentity });
  return Buffer.from(payload, "utf-8")
    .toString("base64")
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");
}

function helperWireResult(agentIdentity = "generated-helper", overrides = {}) {
  return {
    output: "ok",
    tokens_used: 1,
    agent_identity: agentIdentity,
    member_ref: makeMemberRef("mob-1", agentIdentity),
    bounded_result: { label: "summary", status: "completed", text: "ok" },
    session_id: `session-${agentIdentity}`,
    usage: { input_tokens: 2, output_tokens: 1 },
    turns: 1,
    tool_calls: 0,
    ...overrides,
  };
}

const helperOptions = { resultLabel: "summary", maxTextBytes: 4096 };

// ---------------------------------------------------------------------------
// Contract version
// ---------------------------------------------------------------------------

describe("Contract Version", () => {
  it("should be semver format", () => {
    const core = CONTRACT_VERSION.split("-", 1)[0].split("+", 1)[0];
    const parts = core.split(".");
    assert.equal(parts.length, 3);
    for (const part of parts) {
      assert.ok(!isNaN(Number(part)));
    }
  });

  it("matches the published package version", () => {
    assert.equal(CONTRACT_VERSION, packageJson.version);
  });

  // J56: realtime channel-framing types (RealtimeOpenInfo / RealtimeProtocolVersion /
  // RealtimeChannelOpenFrame) deleted as part of the live-adapter-mvp J55 sweep.
  // The corresponding generated-type inventory test was removed.
  it("generated wire types include RuntimeStateResult", () => {
    const generated = fs.readFileSync(
      new URL("../src/generated/types.ts", import.meta.url),
      "utf8",
    );

    assert.match(generated, /export interface RuntimeStateResult \{\n  state: WireRuntimeState;\n\}/);
  });

  it("live WebRTC browser helper requests AEC noise suppression and AGC", () => {
    const constraints = liveWebrtcMediaConstraints();
    assert.deepEqual(constraints, {
      audio: {
        echoCancellation: true,
        noiseSuppression: true,
        autoGainControl: true,
      },
      video: false,
    });
  });
});

describe("Transcript Rewrite Serialization", () => {
  it("serializes edited parsed messages over their preserved raw payload", () => {
    const parsed = MeerkatClient.parseSessionMessage({
      role: "user",
      content: "old",
      created_at: "2026-05-26T10:00:00Z",
      interaction_id: "019405c8-1234-7000-8000-000000000001",
      run_id: "019405c8-1234-7000-8000-000000000002",
      provider_trace_id: "trace-1",
    });
    assert.equal(parsed.interactionId, "019405c8-1234-7000-8000-000000000001");
    assert.equal(parsed.runId, "019405c8-1234-7000-8000-000000000002");

    const serialized = MeerkatClient.serializeTranscriptRewriteMessage({
      ...parsed,
      content: "new",
    });

    assert.deepEqual(serialized, {
      role: "user",
      content: "new",
      created_at: "2026-05-26T10:00:00Z",
      interaction_id: "019405c8-1234-7000-8000-000000000001",
      run_id: "019405c8-1234-7000-8000-000000000002",
      provider_trace_id: "trace-1",
    });
  });

  it("serializes parsed block assistant messages back to wire-shaped blocks", () => {
    const parsed = MeerkatClient.parseSessionMessage({
      role: "block_assistant",
          created_at: "2026-01-01T00:00:00Z",
      created_at: "2026-05-26T10:00:00Z",
      blocks: [
        {
          block_type: "text",
          data: {
            text: "old",
            source: "spoken",
          },
          provider_block_id: "block-1",
        },
      ],
    });

    const serialized = MeerkatClient.serializeTranscriptRewriteMessage({
      ...parsed,
      blocks: [{ ...parsed.blocks[0], text: "new" }],
    });

    assert.deepEqual(serialized, {
      role: "block_assistant",
          created_at: "2026-01-01T00:00:00Z",
      created_at: "2026-05-26T10:00:00Z",
      blocks: [
        {
          block_type: "text",
          data: {
            text: "new",
            source: "spoken",
          },
          provider_block_id: "block-1",
        },
      ],
    });
  });

  it("serializes parsed system_notice messages with a single body alias", () => {
    const parsed = MeerkatClient.parseSessionMessage({
      role: "system_notice",
      kind: "background_job",
      body: "done",
      created_at: "2026-05-26T10:00:00Z",
    });

    const serialized = MeerkatClient.serializeTranscriptRewriteMessage(parsed);

    assert.deepEqual(serialized, {
      role: "system_notice",
      kind: "background_job",
      body: "done",
      created_at: "2026-05-26T10:00:00Z",
    });
    assert.equal(Object.hasOwn(serialized, "content"), false);
  });
});

// ---------------------------------------------------------------------------
// Error hierarchy
// ---------------------------------------------------------------------------

describe("Error Types", () => {
  it("MeerkatError should capture code and message", () => {
    const err = new MeerkatError("TEST_CODE", "test message");
    assert.equal(err.code, "TEST_CODE");
    assert.equal(err.message, "test message");
    assert.ok(err instanceof Error);
  });

  it("CapabilityUnavailableError should extend MeerkatError", () => {
    const err = new CapabilityUnavailableError("CAP_UNAVAIL", "not available");
    assert.ok(err instanceof MeerkatError);
    assert.equal(err.name, "CapabilityUnavailableError");
  });

  it("SessionNotFoundError should extend MeerkatError", () => {
    const err = new SessionNotFoundError("NOT_FOUND", "session gone");
    assert.ok(err instanceof MeerkatError);
    assert.equal(err.name, "SessionNotFoundError");
  });

  it("SkillNotFoundError should extend MeerkatError", () => {
    const err = new SkillNotFoundError("SKILL_NOT_FOUND", "no such skill");
    assert.ok(err instanceof MeerkatError);
    assert.equal(err.name, "SkillNotFoundError");
  });

  it("MeerkatError should support capability hints", () => {
    const err = new MeerkatError("CAP", "msg", undefined, {
      capability_id: "comms",
      message: "build with --features comms",
    });
    assert.ok(err.capabilityHint);
    assert.equal(err.capabilityHint.capability_id, "comms");
  });
});

// ---------------------------------------------------------------------------
// Typed events — parseEvent
// ---------------------------------------------------------------------------

describe("Typed Events", () => {
  it("should parse text_delta with camelCase fields", () => {
    const event = parseEvent({ type: "text_delta", delta: "Hello" });
    assert.equal(event.type, "text_delta");
    if (isTextDelta(event)) {
      assert.equal(event.delta, "Hello");
    } else {
      assert.fail("Expected TextDeltaEvent");
    }
  });

  it("should parse turn_started", () => {
    const event = parseEvent({ type: "turn_started", turn_number: 3 });
    assert.equal(event.type, "turn_started");
    if (event.type === "turn_started") {
      assert.equal(event.turnNumber, 3);
    }
  });

  it("should parse interaction_complete structured output", () => {
    const event = parseEvent({
      type: "interaction_complete",
      interaction_id: "i1",
      result: "{\"answer\":42}",
      structured_output: { answer: 42 },
    });
    assert.equal(event.type, "interaction_complete");
    if (event.type === "interaction_complete") {
      assert.equal(event.interactionId, "i1");
      assert.deepEqual(event.structuredOutput, { answer: 42 });
    }
  });

  it("should parse turn_completed with usage in camelCase", () => {
    const event = parseEvent({
      type: "turn_completed",
      stop_reason: "end_turn",
      usage: { input_tokens: 50, output_tokens: 20 },
    });
    if (isTurnCompleted(event)) {
      assert.equal(event.stopReason, "end_turn");
      assert.equal(event.usage.inputTokens, 50);
      assert.equal(event.usage.outputTokens, 20);
      assert.equal(event.usage.cacheCreationTokens, undefined);
    } else {
      assert.fail("Expected TurnCompletedEvent");
    }
  });

  it("exposes per-call provider/model attribution on turn_completed", () => {
    const event = parseEvent({
      type: "turn_completed",
      stop_reason: "end_turn",
      usage: {
        input_tokens: 120,
        output_tokens: 90,
        cache_creation_tokens: 0,
        cache_read_tokens: 4300,
        accounting: {
          provider: "anthropic",
          model: "claude-opus-5",
          presented_tokens: 4420,
          convention: "anthropic_disjoint_input_components",
          aggregation: "sum_disjoint_provider_components",
        },
      },
    });
    if (isTurnCompleted(event)) {
      assert.equal(event.usage.accounting?.provider, "anthropic");
      assert.equal(event.usage.accounting?.model, "claude-opus-5");
      assert.equal(event.usage.accounting?.presentedTokens, 4420);
      assert.equal(event.usage.accounting?.convention, "anthropic_disjoint_input_components");
      assert.equal(event.usage.accounting?.aggregation, "sum_disjoint_provider_components");
      // The raw per-call counter uses a different denominator than the
      // normalized presented total; both must stay readable.
      assert.equal(event.usage.inputTokens, 120);
    } else {
      assert.fail("Expected TurnCompletedEvent");
    }
  });

  it("accepts turn_completed usage without attribution", () => {
    // Rows written before 0.8.22 carry no `accounting` object.
    const event = parseEvent({
      type: "turn_completed",
      stop_reason: "end_turn",
      usage: { input_tokens: 1, output_tokens: 2 },
    });
    if (isTurnCompleted(event)) {
      assert.equal(event.usage.accounting, undefined);
    } else {
      assert.fail("Expected TurnCompletedEvent");
    }
  });

  it("parses a turn_completed with no usage at all as a completed turn", () => {
    // A provider stream that never sent a usage event still produced an
    // answer. The turn is a completed turn with no accounting: `usage` must be
    // absent, never a fabricated zero row.
    const event = parseEvent({ type: "turn_completed", stop_reason: "end_turn" });
    if (isTurnCompleted(event)) {
      assert.equal(event.stopReason, "end_turn");
      assert.equal(event.usage, undefined);
    } else {
      assert.fail("Expected TurnCompletedEvent");
    }
  });

  it("parses turn_completed for every wire stop reason", () => {
    for (const stopReason of [
      "end_turn",
      "tool_use",
      "max_tokens",
      "stop_sequence",
      "content_filter",
      "cancelled",
      "refusal",
      "pause_turn",
      "context_window_exceeded",
    ]) {
      const event = parseEvent({ type: "turn_completed", stop_reason: stopReason });
      if (isTurnCompleted(event)) {
        assert.equal(event.stopReason, stopReason);
      } else {
        assert.fail(`Expected TurnCompletedEvent for ${stopReason}`);
      }
    }
  });

  it("rejects malformed turn_completed usage attribution", () => {
    const malformed = [
      { provider: "anthropic", model: "claude-opus-5", presented_tokens: 4420 },
      {
        provider: "anthropic",
        model: 7,
        presented_tokens: 4420,
        convention: "c",
        aggregation: "a",
      },
      {
        provider: "anthropic",
        model: "claude-opus-5",
        presented_tokens: "4420",
        convention: "c",
        aggregation: "a",
      },
      "anthropic",
    ];
    for (const accounting of malformed) {
      const event = parseEvent({
        type: "turn_completed",
        stop_reason: "end_turn",
        usage: { input_tokens: 120, output_tokens: 90, accounting },
      });
      assert.equal(
        event.type,
        "malformed_event",
        `malformed attribution must not become a typed event: ${JSON.stringify(accounting)}`,
      );
    }
  });

  it("preserves run_failed typed terminal cause report", () => {
    const event = parseEvent({
      type: "run_failed",
      session_id: "s1",
      error_class: "terminal",
      error: "display text changed by caller",
      error_report: {
        class: "llm",
        message: "machine terminalized LLM failure",
        reason: {
          reason_type: "turn_terminal_cause",
          outcome: "failed",
          cause_kind: "llm_failure",
        },
      },
    });

    assert.equal(event.type, "run_failed");
    if (event.type === "run_failed") {
      assert.equal(event.error, "machine terminalized LLM failure");
      assert.equal(event.errorClass, "llm");
      assert.equal(event.errorReport?.class, "llm");
      assert.equal(event.errorReport?.message, "machine terminalized LLM failure");
      assert.equal(event.errorReport?.reason?.reasonType, "turn_terminal_cause");
      if (event.errorReport?.reason?.reasonType === "turn_terminal_cause") {
        assert.equal(event.errorReport.reason.outcome, "failed");
        assert.equal(event.errorReport.reason.causeKind, "llm_failure");
      }
    }
  });

  it("does not infer run_failed terminal cause from display fields", () => {
    const event = parseEvent({
      type: "run_failed",
      session_id: "s1",
      error_class: "llm",
      error: "LLM failure terminal turn",
      error_report: {
        class: "llm",
        message: "LLM failure terminal turn",
        reason: {
          reason_type: "turn_terminal_cause",
          outcome: "failed",
          cause_kind: "not_a_machine_cause",
        },
      },
    });

    assert.equal(event.type, "run_failed");
    if (event.type === "run_failed") {
      assert.equal(event.errorReport?.reason, undefined);
    }
  });

  it("preserves malformed known event payloads instead of fabricating semantics", () => {
    const cases = [
      {
        raw: { type: "turn_completed", usage: { input_tokens: 50, output_tokens: 20 } },
        reason: "missing stop_reason must not become end_turn",
      },
      {
        raw: {
          type: "turn_completed",
          stop_reason: "end_turn",
          usage: { input_tokens: "oops", output_tokens: 20 },
        },
        reason: "malformed usage must not become token counts",
      },
      {
        raw: {
          type: "tool_config_changed",
          payload: {
            operation: "add",
            target: "filesystem",
            status: "staged",
            settled: "false",
          },
        },
        reason: "non-boolean settled must not become false",
      },
      {
        raw: {
          type: "tool_config_changed",
          payload: {
            operation: "add",
            target: "filesystem",
            status: "staged",
            persisted: "false",
          },
        },
        reason: "non-boolean persisted from rkat-rpc 0.9.3 must not become false",
      },
      {
        raw: {
          type: "tool_config_changed",
          payload: {
            operation: "bogus",
            target: 0,
            status: 0,
            settled: "false",
          },
        },
        reason: "malformed operation/status semantics must not become an empty typed payload",
      },
      {
        raw: {
          type: "tool_call_requested",
          id: "t1",
          name: "search",
          args: "{\"query\":\"rust\"}",
        },
        reason: "tool-call args string JSON must not become semantic args",
      },
    ];

    for (const { raw, reason } of cases) {
      const event = parseEvent(raw);
      assert.equal(event.type, "malformed_event", reason);
      assert.equal(event.rawType, raw.type);
      assert.deepEqual(event.raw, raw);
    }
  });

  it("should parse run_completed", () => {
    const event = parseEvent({
      type: "run_completed",
      session_id: "abc-123",
      result: "Done!",
      structured_output: { answer: 42 },
      usage: { input_tokens: 100, output_tokens: 50 },
      extraction_required: true,
    });
    if (isRunCompleted(event)) {
      assert.equal(event.sessionId, "abc-123");
      assert.equal(event.result, "Done!");
      assert.deepEqual(event.structuredOutput, { answer: 42 });
      assert.equal(event.extractionRequired, true);
      assert.equal(event.usage.inputTokens, 100);
    } else {
      assert.fail("Expected RunCompletedEvent");
    }
  });

  it("should parse extraction terminal events", () => {
    const succeeded = parseEvent({
      type: "extraction_succeeded",
      session_id: "abc-123",
      structured_output: { answer: 42 },
      schema_warnings: [{ provider: "openai", path: "$", message: "warn" }],
    });
    assert.equal(isExtractionSucceeded(succeeded), true);
    if (isExtractionSucceeded(succeeded)) {
      assert.equal(succeeded.sessionId, "abc-123");
      assert.deepEqual(succeeded.structuredOutput, { answer: 42 });
      assert.equal(succeeded.schemaWarnings?.[0].provider, "openai");
    }

    const failed = parseEvent({
      type: "extraction_failed",
      session_id: "abc-123",
      last_output: "main answer",
      attempts: 2,
      reason: "Invalid JSON",
    });
    assert.equal(isExtractionFailed(failed), true);
    if (isExtractionFailed(failed)) {
      assert.equal(failed.lastOutput, "main answer");
      assert.equal(failed.attempts, 2);
      assert.equal(failed.reason, "Invalid JSON");
    }
  });

  it("parses the outcome-unknown interaction failure reason as its own kind", () => {
    const event = parseEvent({
      type: "interaction_failed",
      interaction_id: "interaction-1",
      reason: { kind: "outcome_unknown" },
    });
    assert.equal(event.type, "interaction_failed");
    assert.equal(event.interactionId, "interaction-1");
    assert.deepEqual(event.reason, { kind: "outcome_unknown" });
  });

  it("preserves policy-stop kind, terminality, and provider details on run_failed", () => {
    const reason = {
      reason_type: "llm_provider_error",
      provider_error_kind: "policy_stop",
      provider_error_retryability: "non_retryable",
      provider_error: {
        code: "misalignment_policy_violation",
        message: "Operator review required",
      },
    };
    const raw = {
      type: "run_failed",
      session_id: "session-1",
      terminal_cause_kind: "llm_failure",
      error_report: { class: "llm", message: "Stopped", reason },
    };
    const event = parseEvent(raw);
    assert.equal(event.type, "run_failed");
    assert.equal(event.errorReport.reason.reasonType, "llm_provider_error");
    assert.equal(event.errorReport.reason.providerErrorKind, "policy_stop");
    assert.equal(event.errorReport.reason.providerErrorRetryability, "non_retryable");
    assert.deepEqual(event.errorReport.reason.providerError, reason.provider_error);

    for (const retryability of [undefined, "unknown", true]) {
      assert.equal(parseEvent({
        ...raw,
        error_report: {
          ...raw.error_report,
          reason: { ...reason, provider_error_retryability: retryability },
        },
      }).type, "malformed_event");
    }
  });

  it("keeps a content-filtered reason's typed stop and provider detail (#1888)", () => {
    const detail = {
      provider: "gemini",
      stage: "prompt",
      reason: "BLOCKLIST",
      blocked_categories: ["HARM_CATEGORY_HARASSMENT"],
    };
    const runFailed = (reason) =>
      parseEvent({
        type: "run_failed",
        session_id: "session-1",
        error_report: { class: "content_filtered", message: "Content filtered on turn 1", reason },
      });

    const event = runFailed({ reason_type: "content_filtered", stop: "content_filter", detail });
    assert.equal(event.type, "run_failed");
    assert.equal(event.errorReport.reason.reasonType, "content_filtered");
    assert.equal(event.errorReport.reason.stop, "content_filter");
    assert.deepEqual(event.errorReport.reason.detail, detail);

    for (const malformed of [undefined, "not an object", { stage: "prompt" }]) {
      const reason = { reason_type: "content_filtered", stop: "refusal" };
      if (malformed !== undefined) {
        reason.detail = malformed;
      }
      const parsed = runFailed(reason);
      assert.equal(parsed.errorReport.reason.reasonType, "content_filtered");
      assert.equal(parsed.errorReport.reason.stop, "refusal");
      assert.equal(parsed.errorReport.reason.detail, undefined);
    }

    const unknownStop = runFailed({ reason_type: "content_filtered", stop: "a_future_stop" });
    assert.equal(unknownStop.errorReport.reason.reasonType, "unknown");
    assert.equal(unknownStop.errorReport.reason.rawReasonType, "content_filtered");
  });

  it("preserves hook-denied error_report on run_failed", () => {
    const event = parseEvent({
      type: "run_failed",
      session_id: "session-1",
      error_class: "hook",
      error: "denied",
      error_report: {
        class: "hook",
        message: "denied",
        reason: {
          reason_type: "hook_denied",
          hook_id: "policy-gate",
          point: "pre_tool_execution",
          reason_code: "policy",
        },
      },
    });

    assert.equal(event.type, "run_failed");
    if (event.type === "run_failed") {
      assert.equal(event.errorReport?.class, "hook");
      assert.equal(event.errorReport?.reason?.reason_type, "hook_denied");
      assert.equal(event.errorReport?.reason?.hook_id, "policy-gate");
    }
  });

  it("does not promote string-only hook id mirrors on run_failed error_report", () => {
    const stringOnly = parseEvent({
      type: "run_failed",
      session_id: "session-1",
      error_class: "hook",
      error: "denied",
      error_report: {
        class: "hook",
        message: "denied",
        reason: {
          reason_type: "hook_denied",
          hook_id_string: "legacy-policy-gate",
          point: "pre_tool_execution",
          reason_code: "policy",
        },
      },
    });

    assert.equal(stringOnly.type, "run_failed");
    if (stringOnly.type === "run_failed") {
      assert.equal(stringOnly.errorReport?.reason?.hook_id, undefined);
      assert.equal(
        Object.hasOwn(stringOnly.errorReport?.reason ?? {}, "hook_id_string"),
        false,
      );
    }

    const malformedHookId = parseEvent({
      type: "run_failed",
      session_id: "session-1",
      error_class: "hook",
      error: "denied",
      error_report: {
        class: "hook",
        message: "denied",
        reason: {
          reason_type: "hook_denied",
          hook_id: { value: "policy-gate" },
          point: "pre_tool_execution",
          reason_code: "policy",
        },
      },
    });

    assert.equal(malformedHookId.type, "malformed_event");
    assert.equal(malformedHookId.rawType, "run_failed");

    const timeoutStringMirror = parseEvent({
      type: "run_failed",
      session_id: "session-1",
      error_class: "hook",
      error: "timeout",
      error_report: {
        class: "hook",
        message: "timeout",
        reason: {
          reason_type: "hook_timeout",
          hook_id_string: "legacy-policy-gate",
          timeout_ms: 100,
        },
      },
    });

    assert.equal(timeoutStringMirror.type, "malformed_event");
    assert.equal(timeoutStringMirror.rawType, "run_failed");
  });

  it("should parse tool_call_requested", () => {
    const event = parseEvent({
      type: "tool_call_requested",
      id: "t1",
      name: "search",
      args: { query: "rust" },
    });
    assert.equal(event.type, "tool_call_requested");
    if (event.type === "tool_call_requested") {
      assert.equal(event.name, "search");
      assert.deepEqual(event.args, { query: "rust" });
    }
  });

  it("should parse tool_execution_completed without a result body", () => {
    const event = parseEvent({
      type: "tool_execution_completed",
      id: "t1",
      name: "search",
      is_error: false,
      duration_ms: 42,
    });
    assert.equal(event.type, "tool_execution_completed");
    if (event.type === "tool_execution_completed") {
      assert.equal(event.name, "search");
      assert.equal(event.durationMs, 42);
      assert.equal(event.isError, false);
      // The execution fact carries no body: it is on tool_result_received.
      assert.equal("content" in event, false);
    }
  });

  it("should ignore an older server's body on tool_execution_completed", () => {
    const event = parseEvent({
      type: "tool_execution_completed",
      id: "t1",
      name: "search",
      content: [
        { type: "text", text: "found it" },
        { type: "image", media_type: "image/png", source: "inline", data: "AAAA" },
      ],
      is_error: false,
      duration_ms: 42,
    });
    assert.equal(event.type, "tool_execution_completed");
    if (event.type === "tool_execution_completed") {
      assert.deepEqual(
        [event.id, event.name, event.isError, event.durationMs],
        ["t1", "search", false, 42],
      );
      assert.equal("content" in event, false);
    }
  });

  it("should parse tool_result_received content blocks", () => {
    const event = parseEvent({
      type: "tool_result_received",
      id: "t1",
      name: "search",
      content: [{ type: "text", text: "found it" }],
      is_error: false,
    });
    assert.equal(event.type, "tool_result_received");
    if (event.type === "tool_result_received") {
      assert.deepEqual(event.content, [{ type: "text", text: "found it" }]);
      assert.equal(event.isError, false);
    }
  });

  it("should preserve malformed tool result content blocks", () => {
    const event = parseEvent({
      type: "tool_result_received",
      id: "t1",
      name: "search",
      content: "not blocks",
      is_error: false,
    });

    assert.equal(event.type, "malformed_event");
    if (event.type === "malformed_event") {
      assert.equal(event.error, "content must be a content block array");
    }
  });

  it("should not coerce missing or malformed tool is_error", () => {
    const missing = parseEvent({
      type: "tool_execution_completed",
      id: "t1",
      name: "search",
    });
    const malformed = parseEvent({
      type: "tool_execution_completed",
      id: "t1",
      name: "search",
      is_error: "false",
    });

    assert.equal(missing.type, "tool_execution_completed");
    assert.equal(malformed.type, "tool_execution_completed");
    if (missing.type === "tool_execution_completed" && malformed.type === "tool_execution_completed") {
      assert.equal(missing.isError, undefined);
      assert.equal(malformed.isError, undefined);
      assert.equal(missing.durationMs, undefined);
      assert.equal(malformed.durationMs, undefined);
    }
  });

  it("should parse budget_warning with camelCase", () => {
    const event = parseEvent({
      type: "budget_warning",
      budget_type: "tokens",
      used: 900,
      limit: 1000,
      percent: 90.0,
    });
    assert.equal(event.type, "budget_warning");
    if (event.type === "budget_warning") {
      assert.equal(event.budgetType, "tokens");
      assert.equal(event.percent, 90.0);
    }
  });

  it("should parse compaction_started", () => {
    const event = parseEvent({
      type: "compaction_started",
      input_tokens: 5000,
      estimated_history_tokens: 4000,
      message_count: 12,
    });
    assert.equal(event.type, "compaction_started");
    if (event.type === "compaction_started") {
      assert.equal(event.inputTokens, 5000);
      assert.equal(event.messageCount, 12);
    }
  });

  it("should parse retrying", () => {
    const event = parseEvent({
      type: "retrying",
      attempt: 2,
      max_attempts: 3,
      error: "rate limit",
      delay_ms: 2000,
    });
    assert.equal(event.type, "retrying");
    if (event.type === "retrying") {
      assert.equal(event.attempt, 2);
      assert.equal(event.delayMs, 2000);
      assert.equal(event.maxAttempts, 3);
    }
  });

  it("should parse the canonical retrying schedule and project flat fields", () => {
    const retry = {
      failure: { provider: "anthropic", kind: "rate_limited", message: "slow down" },
      plan: {
        attempt: 2,
        max_retries: 3,
        computed_delay_ms: 1500,
        selected_delay_ms: 2000,
        rate_limit_floor_applied: false,
        budget_capped: false,
      },
    };
    const event = parseEvent({
      type: "retrying",
      retry,
      assistant_message_id: "0190f5c2-4a1e-7c3d-8e2f-000000000001",
    });
    assert.equal(event.type, "retrying");
    if (event.type === "retrying") {
      assert.equal(event.attempt, 2);
      assert.equal(event.maxAttempts, 3);
      assert.equal(event.error, "slow down");
      assert.equal(event.delayMs, 2000);
      assert.deepEqual(event.retry, retry);
      assert.equal(event.assistantMessageId, "0190f5c2-4a1e-7c3d-8e2f-000000000001");
    }
  });

  it("carries the optional assistantMessageId on message-scoped events", () => {
    const id = "0190f5c2-4a1e-7c3d-8e2f-00000000a001";
    for (const raw of [
      { type: "turn_started", turn_number: 0 },
      { type: "text_delta", delta: "he" },
      { type: "text_complete", content: "hello" },
      { type: "turn_completed", stop_reason: "end_turn" },
      {
        type: "run_completed",
        session_id: "s1",
        result: "hello",
        usage: { input_tokens: 1, output_tokens: 1 },
      },
    ]) {
      const legacy = parseEvent({ ...raw });
      assert.equal(legacy.type, raw.type);
      assert.equal(legacy.assistantMessageId, undefined, raw.type);
      const stamped = parseEvent({ ...raw, assistant_message_id: id });
      assert.equal(stamped.type, raw.type);
      assert.equal(stamped.assistantMessageId, id, raw.type);
      const malformed = parseEvent({ ...raw, assistant_message_id: 7 });
      assert.equal(malformed.type, "malformed_event", raw.type);
    }
  });

  it("carries assistantMessageId on block_assistant history rows", () => {
    const row = {
      role: "block_assistant",
      blocks: [{ block_type: "text", data: { text: "same" } }],
      stop_reason: "end_turn",
      created_at: "2026-05-26T10:00:01Z",
    };
    const stamped = MeerkatClient.parseSessionMessage({
      ...row,
      assistant_message_id: "0190f5c2-4a1e-7c3d-8e2f-00000000a001",
    });
    assert.equal(stamped.assistantMessageId, "0190f5c2-4a1e-7c3d-8e2f-00000000a001");
    const legacy = MeerkatClient.parseSessionMessage(row);
    assert.equal(legacy.assistantMessageId, undefined);
  });

  it("carries realtimeOrigin verbatim on realtime block_assistant history rows", () => {
    const origin = {
      session_id: "0190f5c2-4a1e-7c3d-8e2f-00000000b001",
      channel_id: "channel-7",
      canonical_row_sequence: 3,
      provider_item_ids: ["item_a", "item_b"],
    };
    const row = {
      role: "block_assistant",
      blocks: [{ block_type: "transcript", data: { text: "spoken", source: { kind: "spoken" } } }],
      stop_reason: "end_turn",
      created_at: "2026-05-26T10:00:01Z",
    };
    const realtime = MeerkatClient.parseSessionMessage({ ...row, realtime_origin: origin });
    assert.deepEqual(realtime.realtimeOrigin, origin);
    assert.equal(realtime.assistantMessageId, undefined);
    assert.equal(MeerkatClient.parseSessionMessage(row).realtimeOrigin, undefined);
    assert.equal(
      MeerkatClient.parseSessionMessage({ ...row, realtime_origin: null }).realtimeOrigin,
      undefined,
    );
    assert.throws(
      () =>
        MeerkatClient.parseSessionMessage({
          ...row,
          realtime_origin: { ...origin, provider_item_ids: [7] },
        }),
      /provider_item_ids/,
    );
  });

  it("should parse skills_resolved with typed skill identities", () => {
    const sourceUuid = "00000000-0000-4b11-8111-000000000001";
    const event = parseEvent({
      type: "skills_resolved",
      skills: [{ source_uuid: sourceUuid, skill_name: "email-extractor" }],
      injection_bytes: 128,
    });

    assert.equal(event.type, "skills_resolved");
    if (event.type === "skills_resolved") {
      assert.deepEqual(event.skills, [
        { sourceUuid, skillName: "email-extractor" },
      ]);
      assert.equal(event.injectionBytes, 128);
    }
  });

  it("should reject legacy string-only skills_resolved payloads", () => {
    const event = parseEvent({
      type: "skills_resolved",
      skills: ["legacy/ref"],
      injection_bytes: 128,
    });

    assert.equal(event.type, "malformed_event");
    if (event.type === "malformed_event") {
      assert.equal(event.rawType, "skills_resolved");
      assert.match(event.error, /SkillKey/);
    }
  });

  it("should reject skills_resolved missing typed skill identity fields", () => {
    const event = parseEvent({
      type: "skills_resolved",
      skills: [{ source_uuid: "00000000-0000-4b11-8111-000000000001" }],
      injection_bytes: 128,
    });

    assert.equal(event.type, "malformed_event");
    if (event.type === "malformed_event") {
      assert.equal(event.rawType, "skills_resolved");
      assert.match(event.error, /SkillKey/);
    }
  });

  it("should parse skill_resolution_failed with typed key and reason", () => {
    const sourceUuid = "00000000-0000-4b11-8111-000000000001";
    const event = parseEvent({
      type: "skill_resolution_failed",
      skill_key: { source_uuid: sourceUuid, skill_name: "email-extractor" },
      reason: {
        reason_type: "not_found",
        key: { source_uuid: sourceUuid, skill_name: "email-extractor" },
      },
    });

    assert.equal(event.type, "skill_resolution_failed");
    if (event.type === "skill_resolution_failed") {
      assert.deepEqual(event.skillKey, {
        sourceUuid,
        skillName: "email-extractor",
      });
      assert.equal(event.reason.reasonType, "not_found");
      if (event.reason.reasonType === "not_found") {
        assert.deepEqual(event.reason.key, {
          sourceUuid,
          skillName: "email-extractor",
        });
      }
      assert.equal("reference" in event, false);
      assert.equal("error" in event, false);
    }
  });

  it("should parse no_skill_engine with every requested key", () => {
    const sourceUuid = "00000000-0000-4b11-8111-000000000001";
    const event = parseEvent({
      type: "skill_resolution_failed",
      skill_key: { source_uuid: sourceUuid, skill_name: "email-extractor" },
      reason: {
        reason_type: "no_skill_engine",
        requested: [
          { source_uuid: sourceUuid, skill_name: "email-extractor" },
          { source_uuid: sourceUuid, skill_name: "summarizer" },
        ],
      },
    });

    assert.equal(event.type, "skill_resolution_failed");
    if (event.type === "skill_resolution_failed") {
      assert.deepEqual(event.reason, {
        reasonType: "no_skill_engine",
        requested: [
          { sourceUuid, skillName: "email-extractor" },
          { sourceUuid, skillName: "summarizer" },
        ],
      });
    }
  });

  it("should not fabricate no_skill_engine from malformed requested keys", () => {
    const event = parseEvent({
      type: "skill_resolution_failed",
      reason: { reason_type: "no_skill_engine", requested: [{ skill_name: "x" }] },
    });

    assert.equal(event.type, "skill_resolution_failed");
    if (event.type === "skill_resolution_failed") {
      assert.equal(event.reason, undefined);
    }
  });

  it("should parse legacy skill_resolution_failed payloads", () => {
    const event = parseEvent({
      type: "skill_resolution_failed",
      reference: "legacy/ref",
      error: "missing",
    });

    assert.equal(event.type, "skill_resolution_failed");
    if (event.type === "skill_resolution_failed") {
      assert.equal(event.skillKey, undefined);
      assert.equal(event.reason, undefined);
      assert.equal("reference" in event, false);
      assert.equal("error" in event, false);
    }
  });

  it("should not fabricate skill resolution reasons from malformed semantics", () => {
    const event = parseEvent({
      type: "skill_resolution_failed",
      reason: { reason_type: 0, message: "bad" },
      reference: "legacy/ref",
      error: "missing",
    });

    assert.equal(event.type, "skill_resolution_failed");
    if (event.type === "skill_resolution_failed") {
      assert.equal(event.reason, undefined);
    }
  });

  it("should preserve unknown skill resolution reason types as typed unknown", () => {
    const event = parseEvent({
      type: "skill_resolution_failed",
      reason: { reason_type: "future_status", message: "future details" },
      reference: "legacy/ref",
      error: "missing",
    });

    assert.equal(event.type, "skill_resolution_failed");
    if (event.type === "skill_resolution_failed") {
      assert.equal(event.skillKey, undefined);
      assert.deepEqual(event.reason, {
        reasonType: "unknown",
        message: "future details",
        rawReasonType: "future_status",
      });
    }
  });

  it("should not fabricate empty skill keys for keyed failure reasons", () => {
    const event = parseEvent({
      type: "skill_resolution_failed",
      reason: { reason_type: "not_found" },
      reference: "legacy/ref",
      error: "missing",
    });

    assert.equal(event.type, "skill_resolution_failed");
    if (event.type === "skill_resolution_failed") {
      assert.equal(event.skillKey, undefined);
      assert.equal(event.reason, undefined);
    }
  });

  it("fails closed (throws) on an unrecognised type not in the schema inventory", () => {
    // An event whose `type` is not in the generated KNOWN_AGENT_EVENT_TYPES
    // inventory is a contract violation for a version-matched client and must
    // be rejected with a typed error, not laundered into a fabricated
    // UnknownEvent. (Version skew is handled separately.)
    assert.throws(
      () => parseEvent({ type: "future_event_v2", data: "something" }),
      (err) => err instanceof MeerkatError && err.code === "UNKNOWN_EVENT_TYPE",
    );
  });

  it("preserves a frame missing the type discriminant as malformed_event", () => {
    // A frame with no `type` is a malformed wire shape — preserved as a
    // `malformed_event` frame (not fabricated into a typed event, and not a hard
    // throw that would crash a streaming consumer on a control/keepalive frame).
    const event = parseEvent({ delta: "oops" });
    assert.equal(event.type, "malformed_event");
  });

  it("should parse scoped wrapper events", () => {
    const event = parseEvent({
      scope_id: "mob:writer",
      scope_path: [
        { scope: "mob_member", flow_run_id: "run_1", agent_identity: "writer", agent_runtime_id: "writer:1", fence_token: 1 },
      ],
      event: { type: "text_delta", delta: "hello" },
    });
    assert.equal(event.type, "scoped_agent_event");
    if (event.type === "scoped_agent_event") {
      assert.equal(event.scopeId, "mob:writer");
      assert.equal(event.event.type, "text_delta");
      assert.equal(event.scopePath[0].scope, "mob_member");
      if (event.scopePath[0].scope === "mob_member") {
        assert.equal(event.scopePath[0].agent_identity, "writer");
        assert.equal(event.scopePath[0].agent_runtime_id, undefined);
        assert.equal(event.scopePath[0].fence_token, undefined);
      }
    }
  });

  it("derives and verifies canonical scoped attribution", () => {
    const event = parseEvent({
      scope_id: "primary/mob:writer",
      scope_path: [
        { scope: "primary", session_id: "session_1" },
        { scope: "mob_member", flow_run_id: "run_1", agent_identity: "writer" },
      ],
      event: { type: "text_delta", delta: "hello" },
    });

    assert.equal(event.type, "scoped_agent_event");
    if (event.type === "scoped_agent_event") {
      assert.equal(event.scopeId, "primary/mob:writer");
      assert.equal(event.scopePath.length, 2);
    }
  });

  it("rejects incomplete scoped wrappers instead of laundering them as core events", () => {
    const inner = { type: "text_delta", delta: "hello" };
    for (const raw of [
      { scope_path: [], event: inner },
      { scope_id: "primary", event: inner },
      { scope_id: "primary", scope_path: [] },
      { scope_id: "primary", scope_path: [], event: "not-an-object" },
    ]) {
      assert.throws(
        () => parseEvent(raw),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    }
  });

  it("rejects scoped envelope keys even when an outer event type is present", () => {
    for (const scopedField of [
      { event: { type: "text_delta", delta: "inner" } },
      { scope_id: "primary" },
      { scope_path: [] },
    ]) {
      assert.throws(
        () => parseEvent({ type: "text_delta", delta: "hello", ...scopedField }),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          String(error.message).includes("outer `type` must be absent"),
      );
    }
  });

  it("rejects malformed or unknown scope frames instead of fabricating primary attribution", () => {
    const wrapped = (scopePath) => ({
      scope_id: "primary",
      scope_path: scopePath,
      event: { type: "text_delta", delta: "hello" },
    });

    for (const scopePath of [
      [null],
      ["primary"],
      [{ scope: "future_scope", session_id: "session_1" }],
      [{ scope: "primary" }],
      [{ scope: "primary", session_id: "" }],
      [{ scope: "mob_member", flow_run_id: "run_1" }],
      [{ scope: "mob_member", flow_run_id: "", agent_identity: "writer" }],
      [{ scope: "mob_member", flow_run_id: "run_1", agent_identity: "" }],
    ]) {
      assert.throws(
        () => parseEvent(wrapped(scopePath)),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    }
  });

  it("rejects a scoped wrapper whose claimed scope id disagrees with its path", () => {
    assert.throws(
      () => parseEvent({
        scope_id: "primary",
        scope_path: [
          { scope: "mob_member", flow_run_id: "run_1", agent_identity: "writer" },
        ],
        event: { type: "text_delta", delta: "hello" },
      }),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("does not match canonical"),
    );
  });

  it("preserves optional typed MCP setup refusals without deriving them from prose", () => {
    for (const refusal of [undefined, null, "invalid_requirement", "invalid_launch",
      "unsupported_requirement", "backend_unavailable", "preparation_failed",
      "untrusted_configuration_source"]) {
      const status = { kind: "external_tool_delta", phase: "failed",
        detail: "required execution confinement is unsupported by this backend",
        ...(refusal !== undefined ? { confinement_refusal: refusal } : {}) };
      const raw = { type: "tool_config_changed", payload: {
        operation: "reload", target: "local-server", status_info: status, settled: true,
      } };
      const event = parseEvent(raw);
      assert.equal(event.type, "tool_config_changed");
      assert.equal(event.payload.status_info.phase, "failed");
      if (refusal == null) {
        assert.equal(Object.hasOwn(event.payload.status_info, "confinement_refusal"), false);
      } else {
        assert.equal(event.payload.status_info.confinement_refusal, refusal);
      }
      for (const block of [
        { type: "mcp", server_id: "local-server", phase: "failed", settled: true,
          ...(refusal !== undefined ? { confinement_refusal: refusal } : {}) },
        { type: "tool_config", payload: raw.payload },
      ]) {
        const message = { role: "system_notice", kind: "mcp", body: "Continue with available tools.",
          blocks: [block], created_at: "2026-05-26T10:00:00Z" };
        const parsed = MeerkatClient.parseSessionMessage(message);
        assert.deepEqual(MeerkatClient.serializeTranscriptRewriteMessage(parsed), message);
      }
    }
  });

  it("preserves malformed setup refusal events and rejects malformed typed transcript fields", () => {
    for (const refusal of ["future_reason", "", 7, false, {}, []]) {
      const payload = { operation: "add", target: "local-server", settled: true,
        status_info: { kind: "external_tool_delta", phase: "failed", confinement_refusal: refusal } };
      const raw = { type: "tool_config_changed", payload };
      const events = [raw, { type: "text_delta", delta: "permitted sibling" }].map(parseEvent);
      assert.equal(events[0].type, "malformed_event");
      assert.deepEqual(events[0].raw, raw);
      assert.equal(events[1].type, "text_delta");
      assert.equal(events[1].delta, "permitted sibling");
      for (const block of [{ type: "mcp", confinement_refusal: refusal }, { type: "tool_config", payload }]) {
        assert.throws(() => MeerkatClient.parseSessionMessage({
          role: "system_notice", kind: "mcp", blocks: [block], created_at: "2026-05-26T10:00:00Z",
        }), error => error instanceof MeerkatError && error.code === "INVALID_RESPONSE"
          && error.message.includes("confinement_refusal"));
      }
    }
  });

  it("parses canonical system-notice blocks the refusal check does not cover", () => {
    const interrupted = MeerkatClient.parseSessionMessage({
      role: "system_notice", kind: "tool_process_recovery", created_at: "2026-05-26T10:00:00Z",
      blocks: [{
        type: "tool_process_interrupted",
        run_id: "0192f1a2-7c3d-7e4f-8a5b-6c7d8e9f0a1b",
        cessation: { kind: "already_exited" },
        disposition: { kind: "unknown" },
        spawner: { kind: "shell_call" },
        tool_call_id: null,
      }],
    });
    assert.equal(interrupted.role, "system_notice");
    const mcp = MeerkatClient.parseSessionMessage({
      role: "system_notice", kind: "mcp", created_at: "2026-05-26T10:00:00Z",
      blocks: [{ type: "mcp", detail: null, server_id: "local-server", confinement_refusal: null }],
    });
    assert.equal(mcp.role, "system_notice");
    for (const refusal of ["backend_unavailable", null, undefined]) {
      const payload = { operation: "add", target: "local-server", settled: true,
        status_info: { kind: "external_tool_delta", phase: "failed",
          ...(refusal === undefined ? {} : { confinement_refusal: refusal }) } };
      const parsed = MeerkatClient.parseSessionMessage({
        role: "system_notice", kind: "mcp", created_at: "2026-05-26T10:00:00Z",
        blocks: [{ type: "tool_config", payload }],
      });
      assert.equal(parsed.role, "system_notice");
    }
  });

  it("should parse tool_config_changed payload", () => {
    const event = parseEvent({
      type: "tool_config_changed",
      payload: {
        operation: "remove",
        target: "filesystem",
        status_info: {
          kind: "boundary_applied",
          base_changed: true,
          visible_changed: false,
          revision: 9,
        },
        settled: true,
        applied_at_turn: 7,
      },
    });
    assert.equal(event.type, "tool_config_changed");
    if (event.type === "tool_config_changed") {
      assert.equal(event.payload.operation, "remove");
      assert.equal(event.payload.target, "filesystem");
      assert.deepEqual(event.payload.status_info, {
        kind: "boundary_applied",
        base_changed: true,
        visible_changed: false,
        revision: 9,
      });
      assert.equal(event.payload.settled, true);
      assert.equal(event.payload.applied_at_turn, 7);
    }
  });

  it("should parse session history payloads", () => {
    const history = MeerkatClient.parseSessionHistory({
      session_id: "s1",
      session_ref: "ref-1",
      message_count: 3,
      offset: 1,
      limit: 2,
      has_more: true,
      messages: [
        { role: "system", content: "rules", created_at: "2026-01-01T00:00:00Z" },
        {
          role: "block_assistant",
          created_at: "2026-01-01T00:00:00Z",
          blocks: [
            {
              block_type: "tool_use",
              data: { id: "tc_1", name: "search", args: { q: "rust" } },
            },
          ],
          stop_reason: "tool_use",
        },
        {
          role: "block_assistant",
          created_at: "2026-01-01T00:00:00Z",
          blocks: [
            {
              block_type: "tool_use",
              data: { id: "tc_2", name: "lookup", args: { item: "history" } },
            },
          ],
          stop_reason: "end_turn",
        },
      ],
    });

    assert.equal(history.sessionId, "s1");
    assert.equal(history.sessionRef, "ref-1");
    assert.equal(history.limit, 2);
    assert.equal(history.hasMore, true);
    assert.equal(history.messages[1].blocks[0].name, "search");
    assert.equal(history.messages[2].blocks[0].name, "lookup");
  });

  it("should preserve assistant image blocks from session history", () => {
    const history = MeerkatClient.parseSessionHistory({
      session_id: "s1",
      message_count: 1,
      offset: 0,
      has_more: false,
      messages: [
        {
          role: "block_assistant",
          created_at: "2026-01-01T00:00:00Z",
          blocks: [
            {
              block_type: "image",
              data: {
                image_id: "img_1",
                blob_ref: { blob_id: "blob_1", media_type: "image/png" },
                media_type: "image/png",
                width: 1024,
                height: 1536,
                revised_prompt: { disposition: "not_requested" },
                meta: { provider: "open_ai", target_model: "gpt-image-1" },
              },
            },
          ],
          stop_reason: "end_turn",
        },
      ],
    });

    const block = history.messages[0].blocks[0];
    assert.equal(block.blockType, "image");
    assert.equal(block.imageId, "img_1");
    assert.equal(block.blobId, "blob_1");
    assert.equal(block.mediaType, "image/png");
    assert.equal(block.width, 1024);
    assert.equal(block.height, 1536);
    assert.deepEqual(block.revisedPrompt, { disposition: "not_requested" });
    assert.deepEqual(block.meta, { provider: "open_ai", target_model: "gpt-image-1" });
  });

  it("should parse inline video content blocks from history payloads", () => {
    const history = MeerkatClient.parseSessionHistory({
      session_id: "s1",
      message_count: 1,
      offset: 0,
      has_more: false,
      messages: [
        {
          role: "user",
          created_at: "2026-01-01T00:00:00Z",
          content: [
            {
              type: "video",
              media_type: "video/mp4",
              duration_ms: 12000,
              source: "inline",
              data: "AAAA",
            },
          ],
        },
      ],
    });

    assert.equal(history.messages[0].content[0].type, "video");
    assert.equal(history.messages[0].content[0].media_type, "video/mp4");
    assert.equal(history.messages[0].content[0].duration_ms, 12000);
    assert.equal(history.messages[0].content[0].data, "AAAA");
  });

  it("Session.history should delegate to readSessionHistory", async () => {
    const expected = {
      sessionId: "s1",
      messageCount: 0,
      offset: 0,
      limit: undefined,
      hasMore: false,
      messages: [],
    };
    const calls = [];
    const session = new Session(
      {
        readSessionHistory: async (sessionId, options) => {
          calls.push({ sessionId, options });
          return expected;
        },
      },
      {
        sessionId: "s1",
        text: "ok",
        turns: 1,
        toolCalls: 0,
        usage: { inputTokens: 0, outputTokens: 0 },
      },
    );

    const history = await session.history({ offset: 2, limit: 5 });
    assert.deepEqual(calls, [{ sessionId: "s1", options: { offset: 2, limit: 5 } }]);
    assert.equal(history, expected);
  });

  it("DeferredSession.history should delegate to readSessionHistory", async () => {
    const expected = {
      sessionId: "s2",
      messageCount: 0,
      offset: 0,
      limit: undefined,
      hasMore: false,
      messages: [],
    };
    const calls = [];
    const session = new DeferredSession(
      {
        readSessionHistory: async (sessionId, options) => {
          calls.push({ sessionId, options });
          return expected;
        },
      },
      "s2",
    );

    const history = await session.history({ offset: 1 });
    assert.deepEqual(calls, [{ sessionId: "s2", options: { offset: 1 } }]);
    assert.equal(history, expected);
  });

  it("should preserve malformed tool_config_changed payload", () => {
    const raw = {
      type: "tool_config_changed",
      payload: "not-an-object",
    };
    const event = parseEvent({
      type: "tool_config_changed",
      payload: "not-an-object",
    });
    assert.equal(event.type, "malformed_event");
    assert.equal(event.rawType, "tool_config_changed");
    assert.deepEqual(event.raw, raw);
  });

  it("should ignore malformed applied_at_turn in tool_config_changed", () => {
    const event = parseEvent({
      type: "tool_config_changed",
      payload: {
        operation: "add",
        target: "filesystem",
        status: "staged",
        settled: true,
        applied_at_turn: "oops",
      },
    });
    assert.equal(event.type, "tool_config_changed");
    if (event.type === "tool_config_changed") {
      assert.equal(event.payload.applied_at_turn, undefined);
    }
  });

  it("should preserve non-boolean settled in tool_config_changed", () => {
    for (const field of ["settled", "persisted"]) {
      const raw = {
        type: "tool_config_changed",
        payload: {
          operation: "add",
          target: "filesystem",
          status: "staged",
          [field]: "false",
        },
      };
      const event = parseEvent(raw);
      assert.equal(event.type, "malformed_event", field);
      assert.equal(event.rawType, "tool_config_changed");
      assert.deepEqual(event.raw, raw);
    }
  });

  it("derives settled from status_info, as rkat-rpc does, over the stored bit", () => {
    // Payloads stored by rkat-rpc 0.9.3 and earlier are served back with their
    // `persisted`, which was false for changes that had already applied; only a
    // status this SDK does not know falls back to the stored bit.
    const boundary = { kind: "boundary_applied", base_changed: true, visible_changed: true, revision: 2 };
    const catalog = {
      kind: "deferred_catalog_delta", added_hidden_count: 1, removed_hidden_count: 0, pending_source_count: 0,
    };
    const failedClosed = { kind: "warning_failed_closed", error: "scope refused" };
    const delta = (phase) => ({ kind: "external_tool_delta", phase });
    for (const [statusInfo, fields, settled] of [
      [boundary, { persisted: false }, true],
      [catalog, { persisted: false }, true],
      [failedClosed, { persisted: false }, true],
      [boundary, { settled: true }, true],
      [delta("pending"), { persisted: true }, false],
      [delta("draining"), { settled: true }, false],
      [delta("applied"), { persisted: false }, true],
      [delta("forced"), { settled: false }, true],
      [delta("failed"), { persisted: false }, true],
      [delta("pending"), { settled: false, persisted: true }, false],
      [{ kind: "a_later_kind" }, { settled: true }, true],
      [{ kind: "a_later_kind" }, { persisted: false }, false],
      [{ kind: "a_later_kind" }, { settled: false, persisted: true }, false],
      [delta("a_later_phase"), { persisted: true }, true],
    ]) {
      const label = JSON.stringify([statusInfo, fields]);
      const event = parseEvent({ type: "tool_config_changed", payload: {
        operation: "add", target: "filesystem", status_info: statusInfo, ...fields,
      } });
      assert.equal(event.type, "tool_config_changed", label);
      assert.equal(event.payload.settled, settled, label);
      assert.equal(Object.hasOwn(event.payload, "persisted"), false, label);
    }
    const raw = { type: "tool_config_changed", payload: {
      operation: "add", target: "filesystem", status_info: boundary,
    } };
    const missing = parseEvent(raw);
    assert.equal(missing.type, "malformed_event");
    assert.deepEqual(missing.raw, raw);
  });

  it("reads settled or persisted in stored tool-config notices", () => {
    const applied = { kind: "external_tool_delta", phase: "applied" };
    const history = (block) => ({
      session_id: "s1", message_count: 1, offset: 0, has_more: false,
      messages: [{ role: "system_notice", kind: "mcp", body: "Tools changed.",
        blocks: [block], created_at: "2026-05-26T10:00:00Z" }],
    });
    for (const fields of [{ settled: true }, { persisted: false }]) {
      const payload = { operation: "add", target: "local-server", status_info: applied, ...fields };
      for (const block of [
        { type: "tool_config", payload },
        { type: "mcp", server_id: "local-server", ...fields },
      ]) {
        const raw = history(block);
        const parsed = MeerkatClient.parseSessionHistory(raw);
        assert.deepEqual(
          MeerkatClient.serializeTranscriptRewriteMessage(parsed.messages[0]),
          raw.messages[0],
        );
      }
    }
    for (const block of [
      { type: "tool_config", payload: { operation: "add", target: "local-server", status_info: applied } },
      { type: "mcp", settled: "false" },
      { type: "mcp", persisted: "false" },
    ]) {
      assert.throws(() => MeerkatClient.parseSessionHistory(history(block)),
        error => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
        JSON.stringify(block));
    }
  });

  it("should not default malformed tool_config_changed operation/status semantics", () => {
    const raw = {
      type: "tool_config_changed",
      payload: {
        operation: "bogus",
        target: 0,
        status: 0,
        settled: "false",
      },
    };
    const event = parseEvent(raw);

    assert.equal(event.type, "malformed_event");
    assert.equal(event.rawType, "tool_config_changed");
    assert.deepEqual(event.raw, raw);
  });

  it("should parse background_job_completed from typed terminal status", () => {
    const event = parseEvent({
      type: "background_job_completed",
      job_id: "j_123",
      display_name: "sleep 2",
      terminal_status: "failed",
      detail: "exit_code: 1",
    });

    assert.equal(event.type, "background_job_completed");
    if (event.type === "background_job_completed") {
      assert.equal(event.jobId, "j_123");
      assert.equal(event.displayName, "sleep 2");
      assert.equal(event.terminalStatus, "failed");
      assert.equal(event.detail, "exit_code: 1");
    }
  });

  it("should reject background_job_completed without typed terminal status", () => {
    const raw = {
      type: "background_job_completed",
      job_id: "j_123",
      display_name: "sleep 2",
      status: "completed",
      detail: "exit_code: 0",
    };
    const event = parseEvent(raw);

    assert.equal(event.type, "malformed_event");
    assert.equal(event.rawType, "background_job_completed");
    assert.deepEqual(event.raw, raw);
  });

  it("should reject unknown background_job_completed terminal status", () => {
    const raw = {
      type: "background_job_completed",
      job_id: "j_123",
      display_name: "sleep 2",
      status: "completed",
      terminal_status: "success",
      detail: "exit_code: 0",
    };
    const event = parseEvent(raw);

    assert.equal(event.type, "malformed_event");
    assert.equal(event.rawType, "background_job_completed");
    assert.deepEqual(event.raw, raw);
  });

  it("should parse transcript_rewrite_committed with typed record access", () => {
    const record = {
      commit: {
        parent_revision: "rev-parent",
        revision: "rev-next",
      },
      parent_body: { revision: "rev-parent" },
      revision_body: { revision: "rev-next" },
    };
    const event = parseEvent({
      type: "transcript_rewrite_committed",
      session_id: "session-123",
      record,
    });

    assert.equal(event.type, "transcript_rewrite_committed");
    if (event.type === "transcript_rewrite_committed") {
      assert.equal(event.sessionId, "session-123");
      assert.deepEqual(event.record, record);
    }
  });

  it("should reject transcript_rewrite_committed without record", () => {
    const raw = {
      type: "transcript_rewrite_committed",
      session_id: "session-123",
    };
    const event = parseEvent(raw);

    assert.equal(event.type, "malformed_event");
    assert.equal(event.rawType, "transcript_rewrite_committed");
    assert.deepEqual(event.raw, raw);
  });

  const validEnvelope = () => ({
    event_id: "00000000-0000-4000-8000-000000000010",
    source: { type: "callback" },
    seq: 7,
    timestamp_ms: 1_700_000_000_000,
    payload: { type: "text_delta", delta: "hi" },
  });

  it("should reject every missing required standalone envelope fact", () => {
    for (const field of ["event_id", "source", "seq", "timestamp_ms", "payload"]) {
      const raw = validEnvelope();
      delete raw[field];
      assert.throws(
        () => MeerkatClient.parseAgentEventEnvelope(raw),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          String(error.message).includes(field),
      );
    }
  });

  it("should reject malformed standalone envelope scalars", () => {
    for (const [field, value] of [
      ["event_id", 3],
      ["seq", -1],
      ["seq", 1.5],
      ["timestamp_ms", "now"],
    ]) {
      const raw = validEnvelope();
      raw[field] = value;
      assert.throws(
        () => MeerkatClient.parseAgentEventEnvelope(raw),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    }
  });

  it("should reject string-but-non-canonical event UUIDs", () => {
    for (const eventId of [
      "not-a-uuid",
      "019e63c2000070008000000000000010",
      "019E63C2-0000-7000-8000-000000000010",
    ]) {
      const raw = validEnvelope();
      raw.event_id = eventId;
      assert.throws(
        () => MeerkatClient.parseAgentEventEnvelope(raw),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          String(error.message).includes("event_id"),
      );
    }
  });

  it("should use typed event source without trusting legacy source id", () => {
    const envelope = MeerkatClient.parseAgentEventEnvelope({
      event_id: "00000000-0000-4000-8000-000000000010",
      source: {
        type: "session",
        session_id: "00000000-0000-4000-8000-000000000001",
      },
      seq: 7,
      timestamp_ms: 1_700_000_000_000,
      payload: { type: "text_delta", delta: "hi" },
    });

    assert.deepEqual(envelope.source, {
      type: "session",
      sessionId: "00000000-0000-4000-8000-000000000001",
    });
  });

  it("should not classify source from legacy session strings", () => {
    const raw = validEnvelope();
    delete raw.source;
    raw.source_id = "session:00000000-0000-4000-8000-000000000001";
    assert.throws(
      () => MeerkatClient.parseAgentEventEnvelope(raw),
      (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });

  it("should reject malformed typed sources", () => {
    for (const source of [null, "session", { type: "session" }, { type: "unknown" }]) {
      const raw = validEnvelope();
      raw.source = source;
      assert.throws(
        () => MeerkatClient.parseAgentEventEnvelope(raw),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    }
  });

  it("should reject string-but-non-UUID session and interaction sources", () => {
    for (const source of [
      { type: "session", session_id: "session-1" },
      { type: "interaction", interaction_id: "interaction-1" },
    ]) {
      const raw = validEnvelope();
      raw.source = source;
      assert.throws(
        () => MeerkatClient.parseAgentEventEnvelope(raw),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          String(error.message).includes("canonical UUID"),
      );
    }
  });

  it("should preserve the optional mob id", () => {
    const raw = validEnvelope();
    raw.mob_id = "00000000-0000-4000-8000-000000000020";

    const envelope = MeerkatClient.parseAgentEventEnvelope(raw);

    assert.equal(envelope.mobId, "00000000-0000-4000-8000-000000000020");
  });
});

describe("Mob events response parsing", () => {
  it("rejects missing and non-array events", async () => {
    for (const response of [null, {}, { events: null }, { events: "not-an-array" }]) {
      const client = new MeerkatClient();
      client.request = async () => response;
      await assert.rejects(
        () => client.readMobEvents("mob-1"),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    }
  });

  it("preserves every canonical JSON value in a present events array", async () => {
    const client = new MeerkatClient();
    const expected = [null, 1, "event", { cursor: 2 }];
    client.request = async () => ({ events: expected });

    const result = await client.readMobEvents("mob-1");

    assert.deepEqual(result.events, expected);
  });
});

describe("WorkGraph parsers", () => {
  const timestamp = "2026-05-12T12:00:00Z";
  const claimedItem = {
    id: "prep-dentist-ride",
    realm_id: "example",
    namespace: "team/appointments",
    title: "Prep A for non-preferred dentist car",
    status: "in_progress",
    priority: "high",
    failed_child_join_policy: "require_success",
    cancelled_child_join_policy: "require_success",
    completion_policy: { kind: "host_confirmed" },
    labels: ["autism-support", "dentist"],
    owner: {
      key: { kind: "agent", id: "example-coordinator" },
      display_name: "Example Coordinator",
    },
    claim: {
      owner: { key: { kind: "agent", id: "example-coordinator" } },
      claimed_at: timestamp,
    },
    machine_state: { lifecycle_phase: "claimed", revision: 4 },
    revision: 4,
    created_at: timestamp,
    updated_at: timestamp,
    external_refs: [{ kind: "calendar_event", id: "dentist-visit" }],
    evidence_refs: [{ kind: "message_draft", id: "draft-1" }],
  };

  it("a view retains finish_by independently of legacy activation and accepts older rows", () => {
    const target = "2030-01-02T03:04:05Z";
    const item = parseWorkItemView({ ...claimedItem, due_at: timestamp, finish_by: target });
    assert.equal(item.finish_by, target);
    assert.equal(item.due_at, timestamp);
    assert.equal(parseWorkItemView(claimedItem).finish_by, undefined);
    assert.equal(parseWorkItemView({ ...claimedItem, finish_by: null }).finish_by, undefined);
    assert.throws(() => parseWorkItemView({ ...claimedItem, finish_by: 42 }));
    // A view holds every member of the released item, and the target.
    const { finish_by: _target, ...released } = item;
    assert.deepEqual(released, parseWorkItem({ ...claimedItem, due_at: timestamp }));
  });

  it("a view reads both parts of a wait note without changing readiness", () => {
    const note = { reason: "Await input", resume_when: "The reviewer attaches it" };
    const answer = { ...claimedItem, wait_note: note };
    const view = parseWorkItemView(answer);
    assert.deepEqual(view.wait_note, note);
    assert.equal(view.snoozed_until, claimedItem.snoozed_until);
    assert.equal(parseWorkItemView(claimedItem).wait_note, undefined);
    assert.equal(parseWorkItemView({ ...claimedItem, wait_note: null }).wait_note, undefined);
    assert.deepEqual(parseWorkItem(answer), parseWorkItem(claimedItem));
    for (const invalid of [42, {}, { reason: "Waiting" }, { ...note, resume_when: 42 }]) {
      assert.throws(() => parseWorkItemView({ ...claimedItem, wait_note: invalid }));
    }
  });

  it("the released item reader reads an answer that carries finish_by and loses nothing else", () => {
    // `WorkItem` is the type of the last release: it has no finish_by. A
    // client that reads an answer of this release through it reads past the
    // target and keeps every member it knows.
    const answer = { ...claimedItem, due_at: timestamp, finish_by: "2030-01-02T03:04:05Z" };
    const item = parseWorkItem(answer);
    assert.equal("finish_by" in item, false);
    assert.deepEqual(item, parseWorkItem({ ...claimedItem, due_at: timestamp }));
  });

  it("parses typed owners and claims", () => {
    const item = parseWorkItem(claimedItem);

    assert.equal(item.realm_id, "example");
    assert.equal(item.owner?.key.kind, "agent");
    assert.equal(item.claim?.owner.key.id, "example-coordinator");
    assert.deepEqual(item.completion_policy, { kind: "host_confirmed" });
  });

  it("keeps a claim revision distinct from the item revision and accepts older claims", () => {
    const withRevision = (claim_revision) => ({
      ...claimedItem, claim: { ...claimedItem.claim, claim_revision },
    });
    for (const decode of [parseWorkItem, parseWorkItemView]) {
      assert.equal(decode(claimedItem).claim.claim_revision, undefined);
      const item = decode(withRevision(2));
      assert.equal(item.claim.claim_revision, 2);
      assert.equal(item.revision, 4);
      for (const invalid of [true, 2 ** 53]) {
        assert.throws(
          () => decode(withRevision(invalid)),
          (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
        );
      }
    }
  });

  it("accepts the largest lossless integer and rejects the first unsafe integer", () => {
    const item = parseWorkItem({
      ...claimedItem,
      revision: Number.MAX_SAFE_INTEGER,
    });
    assert.equal(item.revision, Number.MAX_SAFE_INTEGER);

    assert.throws(
      () => parseWorkItem({ ...claimedItem, revision: 2 ** 53 }),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("safe integer"),
    );
  });

  it("rejects malformed WorkGraph lifecycle truth", () => {
    assert.throws(
      () => parseWorkItem({ ...claimedItem, status: undefined }),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("WorkItem"),
    );
  });

  it("requires typed WorkGraph claim owners", () => {
    assert.throws(
      () =>
        parseWorkItem({
          ...claimedItem,
          claim: { claimed_at: timestamp },
        }),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("owner"),
    );
  });

  it("rejects payloads missing the required completion policy (no silent default)", () => {
    const { completion_policy: _completionPolicy, ...truncatedItem } = claimedItem;
    assert.throws(
      () => parseWorkItem(truncatedItem),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("completion_policy"),
    );
  });

  it("rejects unknown completion-policy kinds (fail-closed union parse)", () => {
    assert.throws(
      () => parseWorkItem({ ...claimedItem, completion_policy: { kind: "vibes" } }),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("kind"),
    );
  });

  it("rejects malformed WorkGraph attention authority enums", async () => {
    const attention = {
      binding_id: "attention-1",
      target: { kind: "session", session_id: "session-1" },
      work_ref: {
        realm_id: "example",
        namespace: "team/appointments",
        item_id: "prep-dentist-ride",
      },
      mode: "pursue",
      status: { state: "active" },
      delegated_authority: "request_closure",
      created_at: timestamp,
      updated_at: timestamp,
    };
    const clientFor = (entry) => {
      const client = new MeerkatClient();
      client.request = async () => ({ attention: [entry] });
      return client;
    };

    await assert.rejects(
      clientFor({ ...attention, mode: "not_a_mode" }).listWorkGraphAttention(),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("WorkAttentionMode"),
    );
    await assert.rejects(
      clientFor({ ...attention, delegated_authority: "not_authority" }).listWorkGraphAttention(),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("AttentionDelegatedAuthority"),
    );
  });

  it("fails closed when WorkGraph list collections are not arrays", async () => {
    const clientFor = (response) => {
      const client = new MeerkatClient();
      client.request = async () => response;
      return client;
    };
    const invalidResponse = (error) =>
      error instanceof MeerkatError && error.code === "INVALID_RESPONSE";

    await assert.rejects(
      clientFor({ items: "oops" }).listWorkGraphItems({ realm_id: "example" }),
      invalidResponse,
    );
    await assert.rejects(
      clientFor({ items: { not: "a list" } }).listReadyWorkGraphItems({
        realm_id: "example",
      }),
      invalidResponse,
    );
    await assert.rejects(
      clientFor({ events: 42 }).listWorkGraphEvents({ realm_id: "example" }),
      invalidResponse,
    );
  });

  it("decodes unblocked in events and records and rejects unknown event kinds", () => {
    const event = { at: timestamp, realm_id: "example", namespace: "default", item_id: "item-1" };
    const events = [
      { ...event, seq: 7, kind: "blocked" },
      { ...event, seq: 8, kind: "unblocked" },
    ];
    for (const decode of [parseWorkGraphEventsResponse, parseWorkGraphFeedPage]) {
      const page = decode({ events });
      assert.deepEqual(
        page.events.map(({ seq, kind }) => [seq, kind]),
        [[7, "blocked"], [8, "unblocked"]],
      );
      assert.throws(
        () => decode({ events: [{ ...event, kind: "unknown_kind" }] }),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    }
  });

  it("reads WorkGraph events as recorded, beside the released event read", async () => {
    const timestamp = "2026-11-30T10:00:00Z";
    const answer = {
      events: [
        {
          seq: 7,
          realm_id: "example",
          namespace: "team/appointments",
          item_id: "prep-dentist-ride",
          kind: "updated",
          at: timestamp,
          payload: {},
          actor: { kind: "session", id: "019e63c2-0000-7000-8000-0000000000a1" },
          previous_labels: ["x"],
        },
        // As an older server answers it: the event alone.
        {
          seq: 8,
          realm_id: "example",
          namespace: "team/appointments",
          kind: "linked",
          at: timestamp,
        },
      ],
      truncated: true,
      next_after_seq: 8,
      event_high_water_mark: 9,
    };
    const seen = [];
    const client = new MeerkatClient();
    client.request = async (method, params) => {
      seen.push([method, params]);
      return answer;
    };

    const page = await client.listWorkGraphEventRecords({ realm_id: "example", limit: 2 });
    assert.deepEqual(seen, [["workgraph/events", { realm_id: "example", limit: 2 }]]);
    assert.deepEqual(page.events[0].actor, {
      kind: "session",
      id: "019e63c2-0000-7000-8000-0000000000a1",
    });
    assert.deepEqual(page.events[0].previous_labels, ["x"]);
    assert.equal(page.events[0].seq, 7);
    assert.equal(page.events[1].actor, undefined);
    assert.equal(page.events[1].previous_labels, undefined);
    assert.equal(page.truncated, true);
    assert.equal(page.next_after_seq, 8);
    assert.equal(page.event_high_water_mark, 9);

    // The released read of the same answer is the released result: the
    // events alone.
    const released = await client.listWorkGraphEvents({ realm_id: "example", limit: 2 });
    assert.deepEqual(Object.keys(released), ["events"]);
    assert.equal("actor" in released.events[0], false);
    assert.equal("previous_labels" in released.events[0], false);

    const invalidResponse = (error) =>
      error instanceof MeerkatError && error.code === "INVALID_RESPONSE";
    client.request = async () => ({ events: [{ ...answer.events[0], actor: "a" }] });
    await assert.rejects(client.listWorkGraphEventRecords(), invalidResponse);
    client.request = async () => ({ events: 42 });
    await assert.rejects(client.listWorkGraphEventRecords(), invalidResponse);
  });
});

describe("Session wrappers", () => {
  it("createSession returns a runtime-backed Session wrapper", async () => {
    const client = new MeerkatClient();
    const seen = [];
    client.request = async (method, params) => {
      seen.push([method, params]);
      return {
        session_id: "sess-1",
        session_ref: "team/runtime",
        text: "ready",
        turns: 1,
        tool_calls: 0,
        usage: { input_tokens: 12, output_tokens: 4 },
      };
    };

    const session = await client.createSession("Summarise the runtime path");

    assert.ok(session instanceof Session);
    assert.equal(session.id, "sess-1");
    assert.equal(session.ref, "team/runtime");
    assert.equal(session.text, "ready");
    assert.equal(session.lastResult.sessionId, "sess-1");
    assert.deepEqual(seen, [["session/create", { prompt: "Summarise the runtime path" }]]);
  });

  it("createDeferredSession returns a runtime-backed DeferredSession wrapper", async () => {
    const client = new MeerkatClient();
    const seen = [];
    client.request = async (method, params) => {
      seen.push([method, params]);
      return {
        session_id: "sess-2",
        session_ref: "team/deferred",
      };
    };

    const deferred = await client.createDeferredSession("Hold until first turn");

    assert.ok(deferred instanceof DeferredSession);
    assert.equal(deferred.id, "sess-2");
    assert.equal(deferred.ref, "team/deferred");
    assert.deepEqual(seen, [[
      "session/create",
      { prompt: "Hold until first turn", initial_turn: "deferred" },
    ]]);
  });

  it("createDeferredSession rejects malformed success responses", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({ session_ref: "team/deferred" });

    await assert.rejects(
      () => client.createDeferredSession("Hold until first turn"),
      /missing session_id/,
    );
  });

  it("createSession forwards extended creation options", async () => {
    const client = new MeerkatClient();
    const seen = [];
    client.request = async (method, params) => {
      seen.push({ method, params });
      return {
        session_id: "sess-extended",
        text: "ok",
        turns: 1,
        tool_calls: 0,
        usage: { input_tokens: 1, output_tokens: 1 },
      };
    };

    await client.createSession("Hello", {
      labels: { team: "sdk" },
      additionalInstructions: ["be terse"],
      appContext: { tenant: "acme" },
      shellEnv: { FOO: "bar" },
      enableSchedule: true,
      enableWorkGraph: true,
      enableWebSearch: true,
      authBinding: { realm: "dev", binding: "default_openai" },
      externalTools: [{ name: "x", description: "x", input_schema: { type: "object" } }],
    });

    assert.deepEqual(seen[0], {
      method: "session/create",
      params: {
        prompt: "Hello",
        labels: { team: "sdk" },
        additional_instructions: ["be terse"],
        app_context: { tenant: "acme" },
        shell_env: { FOO: "bar" },
        enable_schedule: true,
        enable_workgraph: true,
        enable_web_search: true,
        auth_binding: { realm: "dev", binding: "default_openai" },
        external_tools: [{ name: "x", description: "x", input_schema: { type: "object" } }],
      },
    });
  });

  it("createSession preserves system-prompt override presence", async () => {
    const client = new MeerkatClient();
    const seen = [];
    client.request = async (method, params) => {
      seen.push({ method, params });
      return {
        session_id: `session-${seen.length}`,
        text: "ok",
        turns: 1,
        tool_calls: 0,
        usage: { input_tokens: 1, output_tokens: 1 },
      };
    };

    await client.createSession("inherit");
    await client.createSession("empty", { systemPrompt: "" });
    await client.createSession("disable", { systemPrompt: { action: "disable" } });

    assert.equal("system_prompt" in seen[0].params, false);
    assert.equal(seen[1].params.system_prompt, "");
    assert.deepEqual(seen[2].params.system_prompt, { action: "disable" });
  });

  it("listSessions and readSession parse typed metadata", async () => {
    const client = new MeerkatClient();
    client.request = async (method) => {
      if (method === "session/list") {
        return {
          sessions: [
            {
              session_id: "s1",
              created_at: 10,
              updated_at: 20,
              message_count: 2,
              total_tokens: 9,
              is_active: true,
              labels: { team: "infra" },
            },
          ],
        };
      }
      return {
        session_id: "s1",
        created_at: 10,
        updated_at: 20,
        message_count: 2,
        is_active: false,
        model: "claude-sonnet-4-6",
        provider: "anthropic",
        last_assistant_text: "hello",
        resolved_capabilities: {
          vision: true,
          image_input: true,
          image_tool_results: true,
          inline_video: false,
          realtime: false,
          web_search: true,
          image_generation: true,
        },
        labels: { team: "infra" },
      };
    };

    const sessions = await client.listSessions({ labels: { team: "infra" }, limit: 5, offset: 1 });
    const details = await client.readSession("s1");

    assert.equal(sessions[0].sessionId, "s1");
    assert.equal(sessions[0].totalTokens, 9);
    assert.equal(sessions[0].labels.team, "infra");
    assert.equal(details.model, "claude-sonnet-4-6");
    assert.equal(details.provider, "anthropic");
    assert.equal(details.lastAssistantText, "hello");
    assert.deepEqual(details.resolvedCapabilities, {
      vision: true,
      imageInput: true,
      imageToolResults: true,
      inlineVideo: false,
      realtime: false,
      webSearch: true,
      imageGeneration: true,
    });
  });

  it("listSessions rejects missing required session facts", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      sessions: [
        {
          session_id: "s1",
          created_at: 10,
          updated_at: 20,
          message_count: 2,
          is_active: true,
          labels: {},
        },
      ],
    });

    await assert.rejects(
      () => client.listSessions(),
      /missing total_tokens/,
    );

    client.request = async () => ({});
    await assert.rejects(
      () => client.listSessions(),
      /expected array/,
    );
  });

  it("drops malformed resolved capabilities instead of fabricating false defaults", async () => {
    const client = new MeerkatClient();
    client.request = async (method) => {
      assert.equal(method, "session/read");
      return {
        session_id: "s1",
        created_at: 10,
        updated_at: 20,
        message_count: 2,
        is_active: false,
        model: "claude-sonnet-4-6",
        provider: "anthropic",
        resolved_capabilities: {
          vision: true,
          image_input: true,
          image_tool_results: true,
          inline_video: false,
          realtime: false,
          web_search: "yes",
          image_generation: true,
        },
      };
    };

    const details = await client.readSession("s1");

    assert.equal(details.resolvedCapabilities, undefined);
  });

  it("getBlob rejects missing required blob fields", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      blob_id: "blob-1",
      data: "AAAA",
    });

    await assert.rejects(
      () => client.getBlob("blob-1"),
      /missing media_type/,
    );
  });

  it("session/deferred injectContext call public wrapper", async () => {
    const calls = [];
    const client = new MeerkatClient();
    client.request = async (method, params) => {
      calls.push({ method, params });
      return { status: "applied" };
    };
    const session = new Session(
      client,
      {
        sessionId: "s1",
        text: "ok",
        turns: 1,
        toolCalls: 0,
        usage: { inputTokens: 0, outputTokens: 0 },
      },
    );
    const deferred = new DeferredSession(client, "s2");

    const a = await session.injectContext("ctx", { source: "test", idempotencyKey: "k1" });
    const b = await deferred.injectContext("ctx2");

    assert.equal(a.status, "applied");
    assert.equal(b.status, "applied");
    assert.deepEqual(calls, [
      {
        method: "session/inject_context",
        params: {
          session_id: "s1",
          content: { type: "text", text: "ctx" },
          source: "test",
          idempotency_key: "k1",
        },
      },
      {
        method: "session/inject_context",
        params: { session_id: "s2", content: { type: "text", text: "ctx2" } },
      },
    ]);
  });

  it("injectContext rejects missing or invalid required status", async () => {
    const client = new MeerkatClient();
    for (const response of [{}, { status: "" }, { status: "future" }, { status: 42 }]) {
      client.request = async () => response;
      await assert.rejects(
        () => client.injectContext("s1", "ctx"),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    }
  });

  it("sendPeerResponseTerminal forwards canonical peer id and correlation id", async () => {
    const calls = [];
    const client = new MeerkatClient();
    client.request = async (method, params) => {
      calls.push({ method, params });
      return { status: "accepted" };
    };

    await client.sendPeerResponseTerminal(
      "s1",
      "00000000-0000-4000-8000-000000000161",
      "00000000-0000-4000-8000-000000000162",
      "completed",
      { ok: true },
      { displayName: "analyst" },
    );

    assert.deepEqual(calls, [
      {
        method: "session/peer_response_terminal",
        params: {
          session_id: "s1",
          peer_id: "00000000-0000-4000-8000-000000000161",
          request_id: "00000000-0000-4000-8000-000000000162",
          status: "completed",
          result: { ok: true },
          display_name: "analyst",
        },
      },
    ]);
    assert.equal("peer_name" in calls[0].params, false);
  });

  it("turn/start wrappers include per-turn overrides on streaming and non-streaming calls", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return {
        session_id: "s1",
        text: "ok",
        turns: 1,
        tool_calls: 0,
        usage: { input_tokens: 1, output_tokens: 1 },
      };
    };
    const writes = [];
    client.process = { stdin: { write: (data) => writes.push(data) } };
    client.registerRequest = async () => ({
      session_id: "s1",
      text: "ok",
      turns: 1,
      tool_calls: 0,
      usage: { input_tokens: 1, output_tokens: 1 },
    });

    await client._startTurn("s1", "hello", {
      additionalInstructions: ["a"],
      keepAlive: true,
      model: "m",
      provider: "p",
      selfHostedServerId: "local-b",
      maxTokens: 42,
      systemPrompt: "sys",
      outputSchema: { type: "object" },
      structuredOutputRetries: 3,
      providerParams: { x: 1 },
    });
    client._startTurnStreaming("s1", "hello", {
      additionalInstructions: ["a"],
      keepAlive: true,
      model: "m",
      provider: "p",
      selfHostedServerId: "local-b",
      maxTokens: 42,
      systemPrompt: "sys",
      outputSchema: { type: "object" },
      structuredOutputRetries: 3,
      providerParams: { x: 1 },
    });
    await client._startTurn("s1", "reject empty route", {
      selfHostedServerId: "",
    });
    await client._startTurn("s1", "empty system prompt", {
      systemPrompt: "",
    });
    client._startTurnStreaming("s1", "empty system prompt", {
      systemPrompt: "",
    });

    assert.equal(calls[0].method, "turn/start");
    assert.equal(calls[0].params.additional_instructions[0], "a");
    assert.equal(calls[0].params.keep_alive, true);
    assert.equal(calls[0].params.self_hosted_server_id, "local-b");
    assert.equal(
      JSON.parse(writes[0]).params.self_hosted_server_id,
      "local-b",
    );
    assert.equal(
      calls[1].params.self_hosted_server_id,
      "",
      "an explicit empty route must reach Rust validation instead of becoming inherit",
    );
    assert.equal(
      calls[2].params.system_prompt,
      "",
      "an explicit empty system prompt must remain a present per-turn override",
    );
    assert.equal(
      JSON.parse(writes[1]).params.system_prompt,
      "",
      "streaming must preserve the same empty per-turn override",
    );
  });
});

// ---------------------------------------------------------------------------
// Type guards
// ---------------------------------------------------------------------------

describe("Type Guards", () => {
  it("isTextDelta narrows type", () => {
    const event = parseEvent({ type: "text_delta", delta: "hi" });
    if (isTextDelta(event)) {
      // TypeScript should narrow: event.delta is accessible
      assert.equal(event.delta, "hi");
    } else {
      assert.fail("isTextDelta should return true");
    }
  });

  it("isTextDelta rejects non-text events", () => {
    const event = parseEvent({ type: "turn_started", turn_number: 1 });
    assert.equal(isTextDelta(event), false);
  });
});

// ---------------------------------------------------------------------------
// RunResult parsing (camelCase)
// ---------------------------------------------------------------------------

describe("RunResult parsing", () => {
  it("carries cache, reasoning, run and per-request usage", () => {
    const raw = {
      session_id: "s1",
      text: "ok",
      turns: 2,
      tool_calls: 1,
      usage: {
        input_tokens: 31062,
        output_tokens: 89,
        total_tokens: 31151,
        cache_creation_tokens: 17795,
        cache_read_tokens: 13261,
        reasoning_tokens: 11,
      },
      run_usage: { input_tokens: 17798, output_tokens: 41, total_tokens: 17839, cache_read_tokens: 13261 },
      request_usage: [
        {
          input_tokens: 13264,
          output_tokens: 48,
          total_tokens: 13312,
          cache_read_tokens: 0,
          cache_creation_tokens: 13261,
          reasoning_tokens: 11,
          accounting: {
            provider: "openai",
            model: "gpt-5.6-luna",
            presented_tokens: 13264,
            convention: "open_ai_input_includes_cached_subset",
            aggregation: "provider_inclusive_input_total",
          },
        },
      ],
    };
    const result = MeerkatClient.parseRunResult(raw);
    assert.equal(result.usage.cacheReadTokens, 13261);
    assert.equal(result.usage.reasoningTokens, 11);
    assert.equal(result.runUsage?.inputTokens, 17798);
    assert.equal(result.runUsage?.cacheReadTokens, 13261);
    assert.equal(result.requestUsage?.length, 1);
    assert.equal(result.requestUsage?.[0].reasoningTokens, 11);
    assert.equal(result.requestUsage?.[0].accounting?.presentedTokens, 13264);

    const bare = MeerkatClient.parseRunResult({
      session_id: "s1",
      text: "ok",
      turns: 1,
      tool_calls: 0,
      usage: { input_tokens: 1, output_tokens: 1 },
    });
    assert.equal(bare.runUsage, undefined);
    assert.equal(bare.requestUsage, undefined);
    assert.equal(bare.usage.reasoningTokens, undefined);
  });

  it("should convert wire format to camelCase", () => {
    const raw = {
      session_id: "s1",
      session_ref: "my-ref",
      text: "Hello!",
      turns: 2,
      tool_calls: 1,
      usage: {
        input_tokens: 100,
        output_tokens: 50,
        cache_creation_tokens: 10,
      },
      structured_output: { answer: 42 },
      schema_warnings: [{ provider: "openai", path: "$.foo", message: "bad" }],
      extraction_error: { last_output: "Hello!", attempts: 2, reason: "Invalid JSON" },
    };
    const result = MeerkatClient.parseRunResult(raw);
    assert.equal(result.sessionId, "s1");
    assert.equal(result.sessionRef, "my-ref");
    assert.equal(result.text, "Hello!");
    assert.equal(result.turns, 2);
    assert.equal(result.toolCalls, 1);
    assert.equal(result.usage.inputTokens, 100);
    assert.equal(result.usage.outputTokens, 50);
    assert.equal(result.usage.cacheCreationTokens, 10);
    assert.deepEqual(result.structuredOutput, { answer: 42 });
    assert.deepEqual(result.extractionError, {
      lastOutput: "Hello!",
      attempts: 2,
      reason: "Invalid JSON",
    });
    assert.equal(result.schemaWarnings?.length, 1);
    assert.equal(result.schemaWarnings?.[0].provider, "openai");
  });

  it("should include skillDiagnostics when present", () => {
    const raw = {
      session_id: "s1",
      text: "ok",
      turns: 1,
      tool_calls: 0,
      usage: { input_tokens: 10, output_tokens: 5 },
      skill_diagnostics: {
        source_health: {
          state: "degraded",
          invalid_ratio: 0.25,
          invalid_count: 1,
          total_count: 4,
          failure_streak: 2,
          handshake_failed: false,
        },
        quarantined: [
          {
            identity: {
              source_uuid: "src-1",
              raw_id: "extract/email",
            },
            location: "project",
            error_code: "bad_frontmatter",
            error_class: "ValidationError",
            message: "missing description",
            first_seen_unix_secs: 10,
            last_seen_unix_secs: 20,
          },
        ],
        collection_fault: {
          reason_type: "source_unknown",
          message: "diagnostics source unavailable",
        },
      },
    };
    const result = MeerkatClient.parseRunResult(raw);
    assert.deepEqual(result.skillDiagnostics, {
      sourceHealth: {
        state: "degraded",
        invalidRatio: 0.25,
        invalidCount: 1,
        totalCount: 4,
        failureStreak: 2,
        handshakeFailed: false,
      },
      quarantined: [
        {
          sourceUuid: "src-1",
          skillId: "extract/email",
          location: "project",
          errorCode: "bad_frontmatter",
          errorClass: "ValidationError",
          message: "missing description",
          firstSeenUnixSecs: 10,
          lastSeenUnixSecs: 20,
        },
      ],
      collectionFault: {
        reason_type: "source_unknown",
        message: "diagnostics source unavailable",
      },
    });
  });

  it("should have undefined skillDiagnostics when absent", () => {
    const raw = {
      session_id: "s1",
      text: "ok",
      turns: 1,
      tool_calls: 0,
      usage: { input_tokens: 10, output_tokens: 5 },
    };
    const result = MeerkatClient.parseRunResult(raw);
    assert.equal(result.skillDiagnostics, undefined);
  });

  it("rejects malformed run results instead of fabricating counters", () => {
    assert.throws(
      () => MeerkatClient.parseRunResult({
        text: "ok",
        turns: 1,
        tool_calls: 0,
        usage: { input_tokens: 1, output_tokens: 1 },
      }),
      /missing session_id/,
    );
    assert.doesNotThrow(
      () => MeerkatClient.parseRunResult({
        session_id: "s1",
        text: "",
        turns: 1,
        tool_calls: 0,
        usage: { input_tokens: 1, output_tokens: 1 },
      }),
    );
    assert.throws(
      () => MeerkatClient.parseRunResult({ session_id: "s1", text: "ok", turns: 1, tool_calls: 0 }),
      /missing usage/,
    );
    assert.throws(
      () => MeerkatClient.parseRunResult({
        session_id: "s1",
        text: "ok",
        turns: "1",
        tool_calls: 0,
        usage: { input_tokens: 1, output_tokens: 1 },
      }),
      /turns must be number/,
    );
    assert.throws(
      () => MeerkatClient.parseRunResult({
        session_id: "s1",
        text: "ok",
        turns: 1,
        tool_calls: 0,
        usage: { input_tokens: "oops", output_tokens: 1 },
      }),
      /usage.input_tokens must be number/,
    );
    assert.throws(
      () => MeerkatClient.parseRunResult({
        session_id: "s1",
        text: "ok",
        turns: 1,
        tool_calls: 0,
        usage: { input_tokens: 1, output_tokens: 1 },
        schema_warnings: [{ path: "$", message: "warn" }],
      }),
      /missing provider/,
    );
    assert.throws(
      () => MeerkatClient.parseRunResult({
        session_id: "s1",
        text: "ok",
        turns: 1,
        tool_calls: 0,
        usage: { input_tokens: 1, output_tokens: 1 },
        schema_warnings: "warn",
      }),
      /expected array/,
    );
    assert.throws(
      () => MeerkatClient.parseRunResult({
        session_id: "s1",
        text: "ok",
        turns: 1,
        tool_calls: 0,
        usage: { input_tokens: 1, output_tokens: 1 },
        extraction_error: { last_output: "bad", attempts: 1 },
      }),
      /missing reason/,
    );
    assert.throws(
      () => MeerkatClient.parseRunResult({
        session_id: "s1",
        text: "ok",
        turns: 1,
        tool_calls: 0,
        usage: { input_tokens: 1, output_tokens: 1 },
        extraction_error: "bad",
      }),
      /missing extraction_error/,
    );
    assert.throws(
      () => MeerkatClient.parseRunResult({
        session_id: "s1",
        text: "ok",
        turns: 1,
        tool_calls: 0,
        usage: { input_tokens: 1, output_tokens: 1 },
        skill_diagnostics: {
          quarantined: [],
        },
      }),
      /missing skill_diagnostics.source_health/,
    );
    assert.throws(
      () => MeerkatClient.parseRunResult({
        session_id: "s1",
        text: "ok",
        turns: 1,
        tool_calls: 0,
        usage: { input_tokens: 1, output_tokens: 1 },
        skill_diagnostics: {
          source_health: {
            state: "healthy",
            invalid_ratio: 0,
            invalid_count: 0,
            total_count: 0,
            failure_streak: 0,
            handshake_failed: false,
          },
          quarantined: [{ location: "project" }],
        },
      }),
      /missing skill_diagnostics\.quarantined\[0\]\.identity/,
    );
  });
});

describe("Comms methods", () => {
  it("send/peers route through comms RPC methods", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      if (method === "comms/peers") {
        return { peers: [{ name: "agent-a" }] };
      }
      return { kind: "peer_message_sent", envelope_id: "env-1", delivery: "acked" };
    };

    const sendReceipt = await client.send("s1", {
      kind: "peer_message",
      to: "agent-a",
      body: "hello",
      blocks: [
        { type: "text", text: "hello" },
        { type: "image", media_type: "image/png", source: "inline", data: "AAAA" },
      ],
    });
    const peers = await client.peers("s1");

    assert.equal(sendReceipt.kind, "peer_message_sent");
    assert.equal(sendReceipt.envelope_id, "env-1");
    assert.deepEqual(peers.peers, [{ name: "agent-a" }]);
    assert.deepEqual(calls.map((call) => call.method), ["comms/send", "comms/peers"]);
    assert.deepEqual(calls[0].params.blocks, [
      { type: "text", text: "hello" },
      { type: "image", media_type: "image/png", source: "inline", data: "AAAA" },
    ]);
  });

  it("does not normalize opaque supervisor bridge JSON", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return {
        kind: "peer_request_sent",
        envelope_id: "env-1",
        interaction_id: "interaction-1",
        request_id: "request-1",
        stream_reserved: false,
        delivery: "acked",
      };
    };
    const spec = {
      output_schema: {
        default: { type: "image", data: "digest-covered-example" },
      },
    };

    await client.send("s1", {
      kind: "peer_request",
      to: "agent-a",
      intent: "supervisor.bridge",
      params: {
        command: "materialize_member",
        binding_generation: 1,
        epoch: 2,
        fence_token: 3,
        generation: 4,
        launch: { mode: "fresh" },
        protocol_version: 1,
        spec,
        spec_digest: "digest-1",
        supervisor: {
          address: "inproc://supervisor",
          name: "supervisor",
          peer_id: "pictionary/supervisor/supervisor",
        },
      },
    });

    assert.deepEqual(calls[0].params.params.spec, spec);
    assert.equal(
      Object.hasOwn(calls[0].params.params.spec.output_schema.default, "source"),
      false,
    );
    assert.equal(calls[0].params.params.spec_digest, "digest-1");
  });

  it("Session.peers rejects a missing required peers field", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({});
    const session = new Session(client, {
      sessionId: "s1",
      text: "ready",
      turns: 0,
      toolCalls: 0,
      usage: { inputTokens: 0, outputTokens: 0 },
    });

    await assert.rejects(
      () => session.peers(),
      (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });

  it("rejects malformed and legacy comms/send receipts", async () => {
    const malformed = [
      { kind: "peer_message_sent", delivery: "acked" },
      { kind: "peer_message_sent", envelope_id: "env-1", acked: true },
      {
        kind: "peer_message_sent",
        envelope_id: "env-1",
        delivery: "acked",
        acked: true,
      },
      {
        kind: "peer_request_sent",
        envelope_id: "env-1",
        interaction_id: "interaction-1",
        stream_reserved: false,
      },
      { kind: "input_accepted", interaction_id: "interaction-1" },
      { kind: "legacy_sent", envelope_id: "env-1" },
    ];

    for (const response of malformed) {
      const client = new MeerkatClient();
      client.request = async () => response;
      await assert.rejects(
        () => client.send("s1", { kind: "peer_message", to: "agent-a", body: "hello" }),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    }
  });

  it("readSessionHistory routes through session/history and parses typed messages", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return {
        session_id: params.session_id,
        session_ref: "history-ref",
        message_count: 3,
        offset: params.offset,
        limit: params.limit,
        has_more: false,
        messages: [
          { role: "user", content: "hello", created_at: "2026-01-01T00:00:00Z" },
          {
            role: "block_assistant",
          created_at: "2026-01-01T00:00:00Z",
            blocks: [{ block_type: "text", data: { text: "ok" } }],
            stop_reason: "end_turn",
          },
        ],
      };
    };

    const history = await client.readSessionHistory("s1", { offset: 1, limit: 2 });

    assert.equal(history.sessionId, "s1");
    assert.equal(history.sessionRef, "history-ref");
    assert.equal(history.offset, 1);
    assert.equal(history.limit, 2);
    assert.equal(history.messages[1].role, "block_assistant");
    assert.deepEqual(calls, [
      {
        method: "session/history",
        params: { session_id: "s1", offset: 1, limit: 2 },
      },
    ]);
  });

  it("mcpAdd/mcpRemove/mcpReload send correct RPC methods and payloads", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return {
        session_id: params.session_id,
        operation: method.split("/")[1],
        status: "staged",
        persisted: params.persisted ?? false,
      };
    };

    await client.mcpAdd({
      session_id: "s1",
      server_config: { name: "filesystem", command: "npx" },
      persisted: false,
    });
    await client.mcpRemove({
      session_id: "s1",
      server_name: "filesystem",
      persisted: true,
    });
    await client.mcpReload({
      session_id: "s1",
      server_name: "filesystem",
      persisted: false,
    });

    assert.deepEqual(calls.map((c) => c.method), ["mcp/add", "mcp/remove", "mcp/reload"]);
    assert.equal(calls[0].params.server_config.name, "filesystem");
    assert.equal(Object.hasOwn(calls[0].params, "server_name"), false);
    assert.equal(calls[1].params.persisted, true);
  });

  it("propagates transport/request failures for mcp methods", async () => {
    const client = new MeerkatClient();
    client.request = async () => {
      throw new MeerkatError("TRANSPORT", "boom");
    };

    await assert.rejects(
      () => client.mcpAdd({ session_id: "s1", server_config: { name: "fs", command: "npx" } }),
      /boom/,
    );
    await assert.rejects(
      () => client.mcpRemove({ session_id: "s1", server_name: "fs", persisted: false }),
      /boom/,
    );
    await assert.rejects(
      () => client.mcpReload({ session_id: "s1", persisted: false }),
      /boom/,
    );
  });

  it("rejects malformed mcp response payloads", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      session_id: "s1",
      operation: "add",
      status: "staged",
      persisted: "false",
    });

    await assert.rejects(
      () => client.mcpAdd({ session_id: "s1", server_config: { name: "fs", command: "npx" } }),
      /persisted must be boolean/,
    );
  });
});

describe("Auth wrappers", () => {
  it("forwards optional profile overrides for status and logout", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return {};
    };

    await client.authStatusGet("prod", "claude-console", "primary");
    await client.authLogout("prod", "claude-console", "primary");

    assert.deepEqual(calls, [
      {
        method: "auth/status/get",
        params: {
          realm_id: "prod",
          binding_id: "claude-console",
          profile_id: "primary",
        },
      },
      {
        method: "auth/logout",
        params: {
          realm_id: "prod",
          binding_id: "claude-console",
          profile_id: "primary",
        },
      },
    ]);
  });

  it("preserves explicit empty profile overrides for backend validation", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return {};
    };

    await client.authStatusGet("prod", "claude-console", "");
    await client.authLogout("prod", "claude-console", "");

    assert.deepEqual(calls, [
      {
        method: "auth/status/get",
        params: {
          realm_id: "prod",
          binding_id: "claude-console",
          profile_id: "",
        },
      },
      {
        method: "auth/logout",
        params: {
          realm_id: "prod",
          binding_id: "claude-console",
          profile_id: "",
        },
      },
    ]);
  });

  it("keeps status and logout params unchanged without profile overrides", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return {};
    };

    await client.authStatusGet("prod", "claude-console");
    await client.authLogout("prod", "claude-console");

    assert.deepEqual(calls, [
      {
        method: "auth/status/get",
        params: {
          realm_id: "prod",
          binding_id: "claude-console",
        },
      },
      {
        method: "auth/logout",
        params: {
          realm_id: "prod",
          binding_id: "claude-console",
        },
      },
    ]);
  });

  it("logs out an MCP server target and refuses a binding result", async () => {
    const client = new MeerkatClient();
    const mcp = { server_name: "glean", server_url: "https://glean.example/mcp" };
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return { mcp, cleared: true };
    };

    assert.deepEqual(await client.authMcpLogout(mcp), { mcp, cleared: true });
    assert.deepEqual(calls, [{ method: "auth/logout", params: { mcp } }]);

    client.request = async () => ({
      realm_id: "prod",
      binding_id: "b",
      profile_id: "p",
      cleared: true,
    });
    await assert.rejects(() => client.authMcpLogout(mcp), /binding result/);
  });

  it("cancels an MCP attempt by its reference", async () => {
    const client = new MeerkatClient();
    const mcp = { server_name: "glean", server_url: "https://glean.example/mcp" };
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return { mcp, cancelled: true };
    };

    await client.authLoginCancel({ mcp, attempt_ref: "oauth-action:00ff" });
    assert.deepEqual(calls, [
      { method: "auth/login/cancel", params: { mcp, attempt_ref: "oauth-action:00ff" } },
    ]);
  });
});

describe("Parity wrappers", () => {
  it("retired runtime session wrappers fail before transport", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      throw new Error("retired wrapper reached transport");
    };

    for (const methodName of [
      "_runtimeStatus",
      "_runtimeSubmit",
      "_runtimeSubmission",
      "_runtimeSubmissions",
      "_runtimeRetire",
      "_runtimeReset",
    ]) {
      await assert.rejects(
        async () => {
          await client[methodName]({ session_id: "session-1" });
        },
        (err) => {
          assert.ok(err instanceof MeerkatError);
          assert.equal(err.code, "METHOD_NOT_FOUND");
          assert.match(err.message, /Retired runtime session control methods/);
          return true;
        },
      );
    }

    assert.deepEqual(calls, []);
  });

  it("adds wrappers for session external events and model catalog", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      if (method === "help/ask") {
        return {
          session_id: "help-1",
          text: "rkat mcp add ...",
          turns: 1,
          tool_calls: 0,
          usage: { input_tokens: 10, output_tokens: 20 },
        };
      }
      if (method === "models/catalog") {
        return {
          contract_version: { major: 0, minor: 5, patch: 1 },
          providers: [
            {
              provider: "anthropic",
              default_model_id: "claude-sonnet-4-6",
              models: [
                {
                  id: "claude-sonnet-4-6",
                  display_name: "Claude Sonnet 4.6",
                  tier: "recommended",
                  profile: {
                    model_family: "claude",
                    supports_temperature: true,
                    supports_thinking: true,
                    supports_reasoning: true,
                    vision: true,
                    image_input: true,
                    image_tool_results: true,
                    inline_video: false,
                    realtime: false,
                    supports_web_search: true,
                    image_generation: true,
                    params_schema: {},
                    reasoning_effort_levels: ["low", "medium", "high"],
                  },
                },
              ],
            },
          ],
        };
      }
      return { status: "accepted" };
    };

    const help = await client.askHelp("How do I add an MCP server?", {
      prompt: "Write a game",
      executionMode: "plan_execution",
      model: "claude-sonnet-4-6",
      provider: "anthropic",
      maxTokens: 512,
    });
    const external = await client.sendExternalEvent("s1", "test", { type: "webhook" });
    const catalog = await client.getModelsCatalog();

    assert.equal(help.text, "rkat mcp add ...");
    assert.equal(external.status, "accepted");
    assert.equal(catalog.providers[0].defaultModelId, "claude-sonnet-4-6");
    assert.equal(catalog.providers[0].models[0].profile?.imageGeneration, true);
    assert.equal(catalog.providers[0].models[0].profile?.webSearch, true);
    // The direct route's reasoning effort levels, as the catalog lists them.
    assert.deepEqual(catalog.providers[0].models[0].profile?.reasoningEffortLevels, [
      "low",
      "medium",
      "high",
    ]);
    assert.deepEqual(catalog.contractVersion, { major: 0, minor: 5, patch: 1 });
    assert.deepEqual(calls.map((c) => c.method), [
      "help/ask",
      "session/external_event",
      "models/catalog",
    ]);
    assert.deepEqual(calls[0].params, {
      question: "How do I add an MCP server?",
      prompt: "Write a game",
      execution_mode: "plan_execution",
      model: "claude-sonnet-4-6",
      provider: "anthropic",
      max_tokens: 512,
    });
    assert.equal(calls[1].params.session_id, "s1");
    assert.equal(calls[1].params.kind, "generic_json");
    assert.equal(calls[1].params.event_type, "test");
  });

  it("accepts wire-legal empty display_name/model_family from serde-default self-hosted config", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      contract_version: { major: 0, minor: 5, patch: 1 },
      providers: [
        {
          provider: "self_hosted",
          default_model_id: "my-model",
          models: [
            {
              id: "my-model",
              display_name: "",
              tier: "supported",
              profile: {
                model_family: "",
                supports_temperature: true,
                supports_thinking: false,
                supports_reasoning: false,
                vision: false,
                image_input: false,
                image_tool_results: false,
                inline_video: false,
                realtime: false,
                supports_web_search: false,
                image_generation: false,
                params_schema: {},
              },
            },
          ],
        },
      ],
    });
    const catalog = await client.getModelsCatalog();
    assert.equal(catalog.providers[0].models[0].displayName, "");
    assert.equal(catalog.providers[0].models[0].profile?.modelFamily, "");
  });

  it("rejects missing or malformed models/catalog contract_version", async () => {
    const malformedResponses = [
      { providers: [] },
      { contract_version: { major: -1, minor: 5, patch: 1 }, providers: [] },
    ];

    for (const response of malformedResponses) {
      const client = new MeerkatClient();
      client.request = async (method) => {
        assert.equal(method, "models/catalog");
        return response;
      };

      await assert.rejects(
        () => client.getModelsCatalog(),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          String(error.message).includes("contract_version"),
      );
    }
  });

  it("rejects malformed models/catalog provider, model, and profile fields", async () => {
    const validProfile = {
      model_family: "claude",
      supports_temperature: true,
      supports_thinking: true,
      supports_reasoning: true,
      params_schema: {},
    };
    const validModel = {
      id: "claude-sonnet-4-6",
      display_name: "Claude Sonnet 4.6",
      tier: "supported",
      profile: validProfile,
    };
    const validProvider = {
      provider: "anthropic",
      default_model_id: "claude-sonnet-4-6",
      models: [validModel],
    };
    const base = {
      contract_version: { major: 0, minor: 5, patch: 1 },
      providers: [validProvider],
    };
    const malformedResponses = [
      { ...base, providers: null },
      { ...base, providers: [{ ...validProvider, provider: "" }] },
      { ...base, providers: [{ ...validProvider, models: null }] },
      {
        ...base,
        providers: [{ ...validProvider, models: [{ ...validModel, id: "" }] }],
      },
      {
        ...base,
        providers: [
          { ...validProvider, models: [{ ...validModel, tier: "experimental" }] },
        ],
      },
      {
        ...base,
        providers: [
          {
            ...validProvider,
            models: [
              {
                ...validModel,
                context_window: -1,
              },
            ],
          },
        ],
      },
      {
        ...base,
        providers: [
          {
            ...validProvider,
            models: [
              {
                ...validModel,
                profile: { ...validProfile, supports_reasoning: "yes" },
              },
            ],
          },
        ],
      },
      {
        ...base,
        providers: [
          {
            ...validProvider,
            models: [
              {
                ...validModel,
                profile: { ...validProfile, params_schema: undefined },
              },
            ],
          },
        ],
      },
    ];

    for (const response of malformedResponses) {
      const client = new MeerkatClient();
      client.request = async (method) => {
        assert.equal(method, "models/catalog");
        return response;
      };

      await assert.rejects(
        () => client.getModelsCatalog(),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          String(error.message).includes("models/catalog"),
      );
    }
  });

  it("adds wrappers for schedule APIs", async () => {
    const client = new MeerkatClient();
    const calls = [];
    const schedule = {
      schedule_id: "sch-1",
      phase: "active",
      revision: 1,
      trigger: { type: "once", due_at_utc: "2026-07-11T09:00:00Z" },
      target: { target_kind: "host_runnable", runnable: "test" },
      misfire_policy: { type: "skip" },
      overlap_policy: "skip_if_running",
      missing_target_policy: "mark_misfired",
      next_occurrence_ordinal: 1,
      planning_horizon_days: 30,
      planning_horizon_occurrences: 64,
      created_at_utc: "2026-07-10T09:00:00Z",
      updated_at_utc: "2026-07-10T09:00:00Z",
    };
    const occurrence = {
      occurrence_id: "occ-1",
      schedule_id: "sch-1",
      schedule_revision: 1,
      occurrence_ordinal: 0,
      phase: "pending",
      due_at_utc: "2026-07-11T09:00:00Z",
      trigger_snapshot: schedule.trigger,
      target_snapshot: schedule.target,
      misfire_policy: { type: "skip" },
      overlap_policy: "skip_if_running",
      missing_target_policy: "mark_misfired",
      attempt_count: 0,
      created_at_utc: "2026-07-10T09:00:00Z",
    };
    client.request = async (method, params) => {
      calls.push({ method, params });
      if (method === "schedule/list") {
        return { schedules: [schedule] };
      }
      if (method === "schedule/occurrences") {
        return { occurrences: [occurrence] };
      }
      if (method === "schedule/tools") {
        return { tools: [{ name: "schedule.create" }] };
      }
      return schedule;
    };

    const created = await client.createSchedule({ trigger: {}, target: {} });
    const fetched = await client.getSchedule("sch-1");
    const listed = await client.listSchedules({ labels: { env: "prod" }, limit: 5, offset: 2 });
    const updated = await client.updateSchedule({ scheduleId: "sch-1", update: { name: "new" } });
    await client.pauseSchedule("sch-1");
    await client.resumeSchedule("sch-1");
    await client.deleteSchedule("sch-1");
    const occurrences = await client.listScheduleOccurrences("sch-1", { includeTerminal: false });
    const tools = await client.listScheduleTools();
    await client.callScheduleTool({ name: "schedule.create", arguments: { a: 1 } });

    assert.equal(created.scheduleId, "sch-1");
    assert.deepEqual(created.supersededAckIds, []);
    assert.equal(fetched.scheduleId, "sch-1");
    assert.equal(listed[0].scheduleId, "sch-1");
    assert.equal(updated.scheduleId, "sch-1");
    assert.equal(occurrences.occurrences[0].occurrenceId, "occ-1");
    assert.equal(tools.tools.length, 1);
    assert.deepEqual(calls.map((c) => c.method), [
      "schedule/create",
      "schedule/get",
      "schedule/list",
      "schedule/update",
      "schedule/pause",
      "schedule/resume",
      "schedule/delete",
      "schedule/occurrences",
      "schedule/tools",
      "schedule/call",
    ]);
    assert.deepEqual(calls[2].params, { labels: { env: "prod" }, limit: 5, offset: 2 });
    assert.deepEqual(calls[7].params, { schedule_id: "sch-1", include_terminal: false });
  });

  it("reads and sends a schedule's wake reads, condition and successor", async () => {
    const client = new MeerkatClient();
    const calls = [];
    const released = {
      schedule_id: "sch-1",
      phase: "active",
      revision: 1,
      trigger: { type: "once", due_at_utc: "2026-07-11T09:00:00Z" },
      target: { target_kind: "host_runnable", runnable: "test" },
      misfire_policy: { type: "skip" },
      overlap_policy: "skip_if_running",
      missing_target_policy: "mark_misfired",
      next_occurrence_ordinal: 1,
      planning_horizon_days: 30,
      planning_horizon_occurrences: 64,
      created_at_utc: "2026-07-10T09:00:00Z",
      updated_at_utc: "2026-07-10T09:00:00Z",
    };
    const references = [
      { kind: "work_item", id: "item-1" },
      { kind: "file", path: "notes/plan.md" },
    ];
    const fromLater = [{ kind: "memory", key: "notes" }];
    const occurrence = {
      occurrence_id: "occ-1",
      schedule_id: "sch-1",
      schedule_revision: 1,
      occurrence_ordinal: 0,
      phase: "skipped",
      due_at_utc: "2026-07-11T09:00:00Z",
      trigger_snapshot: released.trigger,
      target_snapshot: released.target,
      misfire_policy: { type: "skip" },
      overlap_policy: "skip_if_running",
      missing_target_policy: "mark_misfired",
      attempt_count: 1,
      created_at_utc: "2026-07-10T09:00:00Z",
    };
    const answers = {
      "schedule/get": {
        ...released,
        read_at_wake: references,
        condition: "business-hours",
        successor: "sch-2",
        ended: { reason: "expired", at_utc: "2026-07-12T09:00:01Z", successor: "sch-2" },
      },
      "schedule/resume": {
        ...released,
        read_at_wake: fromLater,
        // An end whose reason a later release added.
        ended: { reason: "retired", at_utc: "2026-07-12T09:00:01Z" },
      },
      "schedule/occurrences": {
        occurrences: [
          { ...occurrence, condition_not_met: true },
          { ...occurrence, occurrence_id: "occ-2", phase: "completed" },
        ],
      },
    };
    client.request = async (method, params) => {
      calls.push({ method, params });
      return answers[method] ?? released;
    };

    const fetched = await client.getSchedule("sch-1");
    assert.deepEqual(fetched.readAtWake, references);
    assert.equal(fetched.condition, "business-hours");
    assert.equal(fetched.successor, "sch-2");
    assert.equal(fetched.ended.successor, "sch-2");

    // An answer without the members reads as it always did.
    const plain = await client.pauseSchedule("sch-1");
    assert.equal(plain.readAtWake, undefined);
    assert.equal(plain.condition, undefined);
    assert.equal(plain.successor, undefined);

    // Open on a read: a reference of a kind this SDK does not know is kept as it came.
    const later = await client.resumeSchedule("sch-1");
    assert.deepEqual(later.readAtWake, fromLater);
    assert.equal(later.scheduleId, "sch-1");
    // So is the reason of an end: one this SDK does not know is kept as sent.
    assert.equal(later.ended.reason, "retired");
    assert.equal(later.ended.atUtc, "2026-07-12T09:00:01Z");

    // An occurrence its condition skipped says so; another does not.
    const { occurrences } = await client.listScheduleOccurrences("sch-1");
    assert.equal(occurrences[0].conditionNotMet, true);
    assert.equal(occurrences[1].conditionNotMet, undefined);

    // Create and update send the members beside the released request; null removes on an update.
    await client.createSchedule({
      trigger: {},
      target: {},
      readAtWake: references,
      condition: "business-hours",
      successor: "sch-2",
    });
    assert.equal(calls.at(-1).method, "schedule/create");
    assert.deepEqual(calls.at(-1).params.read_at_wake, references);
    assert.equal(calls.at(-1).params.condition, "business-hours");
    assert.equal(calls.at(-1).params.successor, "sch-2");
    await client.updateSchedule({
      scheduleId: "sch-1",
      update: { readAtWake: null, condition: null, successor: null },
    });
    assert.equal(calls.at(-1).method, "schedule/update");
    assert.equal(calls.at(-1).params.read_at_wake, null);
    assert.equal(calls.at(-1).params.condition, null);
    assert.equal(calls.at(-1).params.successor, null);

    // Closed on a write: what no schedule can hold is never sent.
    const sentBefore = calls.length;
    const refused = (error) => error instanceof MeerkatError && error.code === "INVALID_ARGS";
    for (const member of [
      { readAtWake: fromLater },
      { readAtWake: [{ kind: "work_item" }] },
      { readAtWake: [{ kind: "file", path: 7 }] },
      { readAtWake: "item-1" },
      { condition: 7 },
      { successor: 7 },
    ]) {
      await assert.rejects(
        async () => client.createSchedule({ trigger: {}, target: {}, ...member }),
        refused,
      );
      await assert.rejects(
        async () => client.updateSchedule({ scheduleId: "sch-1", update: member }),
        refused,
      );
    }
    assert.equal(calls.length, sentBefore);

    // An answer whose members are not what they should be is refused.
    const invalid = (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE";
    for (const malformed of [
      { ...released, read_at_wake: "item-1" },
      { ...released, read_at_wake: [{ id: "item-1" }] },
      { ...released, condition: 7 },
      { ...released, successor: 7 },
    ]) {
      answers["schedule/get"] = malformed;
      await assert.rejects(async () => client.getSchedule("sch-1"), invalid);
    }
  });

  it("reads an overdue choice it does not know and refuses to send one", async () => {
    const client = new MeerkatClient();
    const calls = [];
    const schedule = {
      schedule_id: "sch-1",
      phase: "active",
      revision: 1,
      trigger: { type: "once", due_at_utc: "2026-07-11T09:00:00Z" },
      target: { target_kind: "host_runnable", runnable: "test" },
      misfire_policy: { type: "catch_up_within", window_seconds: 60 },
      overlap_policy: "skip_if_running",
      missing_target_policy: "mark_misfired",
      next_occurrence_ordinal: 1,
      planning_horizon_days: 30,
      planning_horizon_occurrences: 64,
      created_at_utc: "2026-07-10T09:00:00Z",
      updated_at_utc: "2026-07-10T09:00:00Z",
      expires_at_utc: "2026-07-12T09:00:00Z",
      overdue: "newest_two",
    };
    client.request = async (method, params) => {
      calls.push({ method, params });
      return method === "schedule/list" ? { schedules: [schedule] } : schedule;
    };

    // Every schedule answer keeps the value as it came, the rest intact.
    const fetched = await client.getSchedule("sch-1");
    assert.equal(fetched.overdue, "newest_two");
    assert.equal(fetched.scheduleId, "sch-1");
    assert.equal(fetched.phase, "active");
    assert.equal(fetched.expiresAtUtc, "2026-07-12T09:00:00Z");
    assert.deepEqual(fetched.misfirePolicy, { type: "catch_up_within", window_seconds: 60 });
    const listed = await client.listSchedules();
    assert.equal(listed[0].overdue, "newest_two");
    assert.equal(listed[0].scheduleId, "sch-1");
    const paused = await client.pauseSchedule("sch-1");
    assert.equal(paused.overdue, "newest_two");

    // A write never sends it.
    const sentBefore = calls.length;
    const refused = (error) => error instanceof MeerkatError && error.code === "INVALID_ARGS";
    await assert.rejects(
      async () => client.createSchedule({ trigger: {}, target: {}, overdue: "newest_two" }),
      refused,
    );
    await assert.rejects(
      async () =>
        client.updateSchedule({ scheduleId: "sch-1", update: { overdue: "newest_two" } }),
      refused,
    );
    assert.equal(calls.length, sentBefore);

    // A choice it knows is sent beside the released request.
    await client.createSchedule({ trigger: {}, target: {}, overdue: "latest_only" });
    assert.equal(calls.at(-1).method, "schedule/create");
    assert.equal(calls.at(-1).params.overdue, "latest_only");
  });

  it("rejects missing or malformed schedule result arrays and required facts", async () => {
    const validSchedule = {
      schedule_id: "sch-1",
      phase: "active",
      revision: 1,
      trigger: { type: "once", due_at_utc: "2026-07-11T09:00:00Z" },
      target: { target_kind: "host_runnable", runnable: "test" },
      misfire_policy: { type: "skip" },
      overlap_policy: "skip_if_running",
      missing_target_policy: "mark_misfired",
      next_occurrence_ordinal: 0,
      planning_horizon_days: 1,
      planning_horizon_occurrences: 1,
      created_at_utc: "2026-07-10T09:00:00Z",
      updated_at_utc: "2026-07-10T09:00:00Z",
    };
    const cases = [
      ["schedule/get", null],
      ["schedule/get", { schedule_id: "sch-1" }],
      ["schedule/list", []],
      ["schedule/list", {}],
      ["schedule/list", { schedules: {} }],
      ["schedule/list", { schedules: [{ schedule_id: "sch-1" }] }],
      ["schedule/list", { schedules: [{ ...validSchedule, superseded_ack_ids: null }] }],
      ["schedule/list", { schedules: [{ ...validSchedule, labels: null }] }],
      ["schedule/occurrences", "not-an-object"],
      ["schedule/occurrences", {}],
      ["schedule/occurrences", { occurrences: {} }],
      ["schedule/occurrences", { occurrences: [{ occurrence_id: "occ-1" }] }],
      ["schedule/tools", 1],
      ["schedule/tools", {}],
      ["schedule/tools", { tools: {} }],
      ["schedule/tools", { tools: ["not-an-object"] }],
    ];

    for (const [method, response] of cases) {
      const client = new MeerkatClient();
      client.request = async (requestMethod) => {
        assert.equal(requestMethod, method);
        return response;
      };

      const call =
        method === "schedule/get"
          ? () => client.getSchedule("sch-1")
          : method === "schedule/list"
            ? () => client.listSchedules()
            : method === "schedule/occurrences"
              ? () => client.listScheduleOccurrences("sch-1")
              : () => client.listScheduleTools();

      await assert.rejects(
        call,
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    }
  });

  it("adds wrappers for WorkGraph read-only APIs", async () => {
    const client = new MeerkatClient();
    const calls = [];
    const timestamp = "2026-05-12T12:00:00Z";
    const item = {
      id: "prep-dentist-ride",
      realm_id: "example",
      namespace: "team/appointments",
      title: "Prep A for non-preferred dentist car",
      status: "open",
      priority: "high",
      failed_child_join_policy: "require_success",
      cancelled_child_join_policy: "require_success",
      completion_policy: { kind: "self_attest" },
      labels: ["autism-support", "dentist"],
      machine_state: { lifecycle_phase: "open", revision: 1 },
      revision: 1,
      created_at: timestamp,
      updated_at: timestamp,
      external_refs: [{ kind: "calendar_event", id: "dentist-visit" }],
      evidence_refs: [{ kind: "message_draft", id: "draft-1" }],
    };
    const attention = {
      binding_id: "attention-1",
      target: { kind: "session", session_id: "session-1" },
      work_ref: {
        realm_id: "example",
        namespace: "team/appointments",
        item_id: "prep-dentist-ride",
      },
      mode: "pursue",
      status: { state: "active" },
      delegated_authority: "request_closure",
      projection_policy: { include_parent_context: true, max_text_chars: 12000 },
      machine_state: { revision: 1 },
      created_at: timestamp,
      updated_at: timestamp,
    };
    client.request = async (method, params) => {
      calls.push({ method, params });
      if (method === "workgraph/get") {
        return item;
      }
      if (method === "workgraph/list" || method === "workgraph/ready") {
        return { items: [item] };
      }
      if (method === "workgraph/snapshot") {
        return {
          realm_id: "example",
          namespace: "team/appointments",
          all_namespaces: false,
          captured_at: timestamp,
          event_high_water_mark: 7,
          items: [item],
          edges: [],
          attention: [attention],
          ready_item_ids: ["prep-dentist-ride"],
        };
      }
      if (method === "workgraph/events") {
        return {
          events: [{
            seq: 7,
            realm_id: "example",
            namespace: "team/appointments",
            item_id: "prep-dentist-ride",
            kind: "created",
            at: timestamp,
            payload: {},
          }],
        };
      }
      if (method === "workgraph/goal/status") {
        return { item, attention };
      }
      if (method === "workgraph/attention/list") {
        return { attention: [attention] };
      }
      throw new Error(`unexpected method ${method}`);
    };

    const fetched = await client.getWorkGraphItem("prep-dentist-ride", {
      realmId: "example",
      namespace: "team/appointments",
    });
    const listed = await client.listWorkGraphItems({ realm_id: "example", limit: 5 });
    const ready = await client.listReadyWorkGraphItems({
      namespace: "team/appointments",
      limit: 3,
    });
    const snapshot = await client.getWorkGraphSnapshot({
      realm_id: "example",
      namespace: "team/appointments",
    });
    const events = await client.listWorkGraphEvents({ realm_id: "example", limit: 10 });
    const goal = await client.getWorkGraphGoalStatus({
      binding_id: "attention-1",
      realm_id: "example",
      namespace: "team/appointments",
    });
    const attentionList = await client.listWorkGraphAttention({
      realm_id: "example",
      status: { state: "active" },
      target: { kind: "session", session_id: "session-1" },
    });

    assert.equal(fetched.id, "prep-dentist-ride");
    assert.equal(fetched.claim, undefined);
    assert.deepEqual(fetched.evidence_refs, [{ kind: "message_draft", id: "draft-1" }]);
    assert.equal(listed.items[0].priority, "high");
    assert.equal(ready.items[0].status, "open");
    assert.deepEqual(snapshot.ready_item_ids, ["prep-dentist-ride"]);
    assert.equal(snapshot.attention[0].binding_id, "attention-1");
    assert.equal(events.events[0].kind, "created");
    assert.equal(goal.item.id, "prep-dentist-ride");
    assert.equal(goal.attention.binding_id, "attention-1");
    assert.equal(attentionList.attention[0].binding_id, "attention-1");
    assert.deepEqual(attentionList.attention[0].target, {
      kind: "session",
      session_id: "session-1",
    });
    assert.deepEqual(calls.map((c) => c.method), [
      "workgraph/get",
      "workgraph/list",
      "workgraph/ready",
      "workgraph/snapshot",
      "workgraph/events",
      "workgraph/goal/status",
      "workgraph/attention/list",
    ]);
    assert.deepEqual(calls[0].params, {
      id: "prep-dentist-ride",
      realm_id: "example",
      namespace: "team/appointments",
    });
    assert.deepEqual(calls[1].params, { realm_id: "example", limit: 5 });
    assert.deepEqual(calls[2].params, { namespace: "team/appointments", limit: 3 });
    assert.deepEqual(calls[5].params, {
      binding_id: "attention-1",
      realm_id: "example",
      namespace: "team/appointments",
    });
    assert.deepEqual(calls[6].params, {
      realm_id: "example",
      status: { state: "active" },
      target: { kind: "session", session_id: "session-1" },
    });
  });

  it("reads how WorkGraph waits stand through the typed wrapper", async () => {
    const client = new MeerkatClient();
    const calls = [];
    const timestamp = "2026-12-01T12:00:00Z";
    const waiter = { kind: "session", session_id: "session-1" };
    const row = {
      wait_id: "wait-1",
      item_id: "prep-dentist-ride",
      until: "closed",
      deadline_at: timestamp,
      created_at: timestamp,
      state: "timed_out",
      ended_at: timestamp,
      waiter_wake: "owed",
      owner_wake: "not_owed",
    };
    const answers = [
      { waits: [row], truncated: false },
      { waits: [], truncated: false },
      { waits: [{ wait_id: "only-an-id" }], truncated: false },
    ];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return answers[calls.length - 1];
    };

    const owed = await client.listWorkGraphWaits({ waiter, owed_only: true });
    const everything = await client.listWorkGraphWaits();

    assert.deepEqual(owed.waits, [row]);
    assert.equal(owed.truncated, false);
    assert.deepEqual(everything.waits, []);
    assert.deepEqual(calls, [
      { method: "workgraph/waits", params: { waiter, owed_only: true } },
      { method: "workgraph/waits", params: {} },
    ]);

    // The generated parser refuses a row that lacks the wait's own facts.
    await assert.rejects(
      client.listWorkGraphWaits(),
      (error) =>
        error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });

  it("keeps a wait status word it does not know and answers the rest of the list", async () => {
    // The five words of a wait row are status words of a read; the
    // server's vocabularies may grow. A word this SDK does not know is kept
    // as it is. A value that is no word at all is still refused.
    const client = new MeerkatClient();
    const timestamp = "2026-12-01T12:00:00Z";
    const row = {
      wait_id: "wait-1",
      item_id: "prep-dentist-ride",
      until: "claimed",
      deadline_at: timestamp,
      created_at: timestamp,
      state: "held_by_host",
      waiter_wake: "parked",
      owner_wake: "not_owed",
      on: "subtree",
      ended_by: "host_retired",
    };
    const { on: _on, ended_by: _endedBy, ...withoutTheNewWords } = row;
    const known = {
      ...withoutTheNewWords,
      wait_id: "wait-2",
      until: "closed",
      state: "waiting",
      waiter_wake: "not_owed",
    };
    const answers = [
      { waits: [row, known], truncated: false },
      { waits: [{ ...row, state: 7 }], truncated: false },
      { waits: [{ ...row, on: 7 }], truncated: false },
      { waits: [{ ...row, ended_by: 7 }], truncated: false },
    ];
    let calls = 0;
    client.request = async () => answers[calls++];

    const page = await client.listWorkGraphWaits();
    assert.deepEqual(page.waits, [row, known]);

    for (let refused = 0; refused < 3; refused += 1) {
      await assert.rejects(
        client.listWorkGraphWaits(),
        (error) =>
          error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    }
  });

  it("reads a wait for evidence and a wait on a checklist", async () => {
    // Such a wait carries what it waits for and over what, the evidence
    // count it was opened at and, once ended, what ended it. `item_closed`
    // is the state of a wait for evidence whose item closed first.
    const client = new MeerkatClient();
    const timestamp = "2026-12-01T12:00:00Z";
    const forEvidence = {
      wait_id: "wait-1",
      item_id: "prep-dentist-ride",
      until: "evidence",
      deadline_at: timestamp,
      created_at: timestamp,
      state: "item_closed",
      ended_at: timestamp,
      waiter_wake: "owed",
      owner_wake: "not_owed",
      evidence_count_at_open: 2,
      ended_by: "item_closed_first",
    };
    const onChecklist = {
      ...forEvidence,
      wait_id: "wait-2",
      on: "checklist",
      state: "satisfied",
      ended_by: "condition_met",
      evidence_count_at_open: 0,
    };
    client.request = async () => ({
      waits: [forEvidence, onChecklist],
      truncated: false,
    });

    const page = await client.listWorkGraphWaits();
    assert.deepEqual(page.waits, [forEvidence, onChecklist]);
  });

  it("fails closed on malformed WorkGraph list entries (generated parsers)", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({ items: [{ id: "only-an-id" }] });
    await assert.rejects(
      client.listWorkGraphItems({ realm_id: "example" }),
      (error) =>
        error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });

  it("adds wrappers for mob events, batch spawn, and profile CRUD", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      if (method === "mob/spawn") {
        return {
          mob_id: params.mob_id,
          agent_identity: params.agent_identity,
          member_ref: makeMemberRef(params.mob_id, params.agent_identity),
        };
      }
      if (method === "mob/append_system_context") {
        return { status: "applied", mob_id: params.mob_id, agent_identity: params.agent_identity };
      }
      if (method === "mob/spawn_many") {
        return {
          results: [{
            status: "spawned",
            result: {
              agent_identity: "worker-1",
              member_ref: makeMemberRef(params.mob_id, "worker-1"),
            },
          }, {
            status: "failed",
            result: {
              cause: "profile_not_found",
              message: "profile missing",
              structured_data: {
                cause: "provider_auth",
                kind: "interactive_login_required",
                provider: "openai",
              },
            },
          }],
        };
      }
      if (method === "mob/turn_start") {
        return { status: "started" };
      }
      if (method === "mob/events") {
        return { events: [{ cursor: 1 }] };
      }
      if (method === "mob/profile/list") {
        return {
          profiles: [
            {
              name: "worker",
              revision: 1,
              profile: { model: "claude-sonnet-4-6", tools: { comms: true } },
            },
          ],
        };
      }
      if (method === "mob/profile/delete") {
        return { name: "worker", deleted_revision: 2 };
      }
      if (method === "mob/profile/get") {
        return { not_found: true, name: "missing" };
      }
      return {
        name: "worker",
        revision: 1,
        profile: { model: "claude-sonnet-4-6", tools: { comms: true } },
      };
    };

    const spawnedOne = await client.spawnMobMember("mob-1", {
      profile: "worker",
      agentIdentity: "worker-0",
      initialMessage: [{ type: "text", text: "hello" }],
      runtimeMode: "autonomous_host",
      backend: "session",
      labels: { role: "worker" },
      context: { ticket: "LUC-134" },
      additionalInstructions: ["stay focused"],
      binding: { kind: "session" },
      shellEnv: { TEST_MODE: "1" },
      autoWireParent: true,
      launchMode: { mode: "fresh" },
      toolAccessPolicy: { type: "allow_list", value: ["grep"] },
      placement: "host-b-peer",
      inheritedToolFilter: { Allow: ["grep"] },
      overrideProfile: {
        model: "claude-sonnet-4-6",
        tools: { shell: true },
      },
      authBinding: { realm: "dev", binding: "default_anthropic" },
    });
    const spawned = await client.spawnMobMembers("mob-1", [{
      profile: "worker",
      agentIdentity: "worker-1",
      placement: "host-c-peer",
      authBinding: { realm: "dev", binding: "default_anthropic" },
    }]);
    await client.mobTurnStart(
      "mob-1",
      "worker-1",
      [{ type: "text", text: "continue" }],
      {
        skillRefs: [{ sourceUuid: "00000000-0000-4000-8000-000000000001", skillName: "read" }],
        turnToolOverlay: { allowedTools: ["read"], blockedTools: [] },
        additionalInstructions: ["stay concise"],
        keepAlive: true,
        model: "gpt-test",
        provider: "openai",
        maxTokens: 128,
        systemPrompt: "system",
        outputSchema: { type: "object" },
        structuredOutputRetries: 2,
        providerParams: { action: "set", value: { temperature: 0.2 } },
        authBinding: {
          action: "set",
          value: { realm: "dev", binding: "default_openai" },
        },
      },
    );
    const append = await client.appendMobSystemContext("mob-1", "worker-1", "remember this");
    const events = await client.readMobEvents("mob-1", { afterCursor: 10, limit: 5 });
    const created = await client.createMobProfile("worker", { model: "claude-sonnet-4-6" });
    const got = await client.getMobProfile("missing");
    const listed = await client.listMobProfiles();
    const updated = await client.updateMobProfile("worker", { model: "claude-opus-4-8" }, 1);
    const deleted = await client.deleteMobProfile("worker", 2);

    assert.equal(spawnedOne.agentIdentity, "worker-0");
    assert.equal(spawnedOne.memberRef, makeMemberRef("mob-1", "worker-0"));
    assert.equal(spawnedOne.agentRuntimeId, undefined);
    assert.equal(spawnedOne.fenceToken, undefined);
    assert.equal(spawned[0].status, "spawned");
    assert.equal(spawned[0].result.agent_identity, "worker-1");
    assert.equal(spawned[0].result.member_ref, makeMemberRef("mob-1", "worker-1"));
    assert.equal(spawned[1].status, "failed");
    assert.equal(spawned[1].result.cause, "profile_not_found");
    assert.equal(spawned[1].result.message, "profile missing");
    assert.deepEqual(spawned[1].result.structured_data, {
      cause: "provider_auth",
      kind: "interactive_login_required",
      provider: "openai",
    });
    assert.equal(append.agent_identity, "worker-1");
    assert.equal(events.events.length, 1);
    assert.equal(created.notFound, false);
    assert.equal(got.notFound, true);
    assert.equal(listed.length, 1);
    assert.equal(updated.notFound, false);
    assert.equal(deleted.deletedRevision, 2);
    assert.deepEqual(calls.map((c) => c.method), [
      "mob/spawn",
      "mob/spawn_many",
      "mob/turn_start",
      "mob/append_system_context",
      "mob/events",
      "mob/profile/create",
      "mob/profile/get",
      "mob/profile/list",
      "mob/profile/update",
      "mob/profile/delete",
    ]);
    assert.deepEqual(calls[0].params, {
      mob_id: "mob-1",
      profile: "worker",
      agent_identity: "worker-0",
      initial_message: [{ type: "text", text: "hello" }],
      runtime_mode: "autonomous_host",
      backend: "session",
      labels: { role: "worker" },
      context: { ticket: "LUC-134" },
      additional_instructions: ["stay focused"],
      binding: { kind: "session" },
      shell_env: { TEST_MODE: "1" },
      auto_wire_parent: true,
      launch_mode: { mode: "fresh" },
      tool_access_policy: { type: "allow_list", value: ["grep"] },
      placement: "host-b-peer",
      inherited_tool_filter: { Allow: ["grep"] },
      override_profile: {
        model: "claude-sonnet-4-6",
        tools: { shell: true },
      },
      auth_binding: { realm: "dev", binding: "default_anthropic" },
    });
    assert.deepEqual(calls[1].params.specs[0].auth_binding, {
      realm: "dev",
      binding: "default_anthropic",
    });
    assert.equal(calls[1].params.specs[0].placement, "host-c-peer");
    assert.deepEqual(calls[2].params, {
      mob_id: "mob-1",
      agent_identity: "worker-1",
      prompt: [{ type: "text", text: "continue" }],
      skill_refs: [
        {
          kind: "structured",
          source_uuid: "00000000-0000-4000-8000-000000000001",
          skill_name: "read",
        },
      ],
      turn_tool_overlay: { allowed_tools: ["read"], blocked_tools: [] },
      additional_instructions: ["stay concise"],
      keep_alive: true,
      model: "gpt-test",
      provider: "openai",
      max_tokens: 128,
      system_prompt: "system",
      output_schema: { type: "object" },
      structured_output_retries: 2,
      provider_params: { action: "set", value: { temperature: 0.2 } },
      auth_binding: {
        action: "set",
        value: { realm: "dev", binding: "default_openai" },
      },
    });
    assert.equal(calls[4].params.after_cursor, 10);
    assert.equal(calls[4].params.limit, 5);
  });

  it("sends kickoff_notices only for a spawn that states it", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      if (method === "mob/spawn") {
        return {
          mob_id: params.mob_id,
          agent_identity: params.agent_identity,
          member_ref: makeMemberRef(params.mob_id, params.agent_identity),
        };
      }
      return {
        results: params.specs.map((spec) => ({
          status: "spawned",
          result: {
            agent_identity: spec.agent_identity,
            member_ref: makeMemberRef(params.mob_id, spec.agent_identity),
          },
        })),
      };
    };

    await client.spawnMobMember("mob-1", {
      profile: "worker",
      agentIdentity: "quiet",
      kickoffNotices: "off",
    });
    await client.spawnMobMember("mob-1", {
      profile: "worker",
      agentIdentity: "plain",
    });
    await client.spawnMobMembers("mob-1", [
      { profile: "worker", agentIdentity: "quiet-2", kickoffNotices: "off" },
      { profile: "worker", agentIdentity: "plain-2" },
    ]);

    assert.deepEqual(calls.map((call) => call.method), [
      "mob/spawn",
      "mob/spawn",
      "mob/spawn_many",
    ]);
    assert.equal(calls[0].params.kickoff_notices, "off");
    assert.equal("kickoff_notices" in calls[1].params, false);
    assert.equal(calls[2].params.specs[0].kickoff_notices, "off");
    assert.equal("kickoff_notices" in calls[2].params.specs[1], false);
  });

  it("rejects malformed mob wrapper success responses instead of fabricating defaults", async () => {
    const client = new MeerkatClient();
    client.requireCapability = () => {};

    client.request = async () => ({});
    await assert.rejects(
      () => client.createMob({ definition: { id: "mob-1", profiles: {} } }),
      /missing mob_id/,
    );
    await assert.rejects(
      () => client.listMobs(),
      /expected array/,
    );

    client.request = async (method) => {
      if (method === "mob/cancel_work") {
        return { ok: true };
      }
      if (method === "mob/cancel_all_work") {
        return { mob_id: "mob-1" };
      }
      if (method === "mob/profile/list") {
        return {};
      }
      if (method === "mob/flows") {
        return { mob_id: "mob-1", flows: ["incident", 42] };
      }
      if (method === "mob/flow_run") {
        return {};
      }
      return {};
    };

    await assert.rejects(
      () => client.mobCancelWork("mob-1", "work-1"),
      /missing mob_id/,
    );
    await assert.rejects(
      () => client.mobCancelAllWork({ memberRef: makeMemberRef("mob-1", "worker-1") }),
      /ok must be boolean/,
    );
    await assert.rejects(
      () => client.listMobProfiles(),
      /expected array/,
    );
    await assert.rejects(
      () => client.listMobFlows("mob-1"),
      /flows\[1\] must be string/,
    );
    await assert.rejects(
      () => client.runMobFlow("mob-1", "incident"),
      /missing run_id/,
    );
  });

  it("rejects mob spawn receipts missing server-owned identity fields", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      member_ref: makeMemberRef("mob-1", "worker-1"),
    });

    await assert.rejects(
      () => client.spawnMobMember("mob-1", {
        profile: "worker",
        agentIdentity: "worker-1",
      }),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("missing mob_id"),
    );
  });

  it("passes mob_turn_start tri-state overrides through unchanged", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return { status: "started" };
    };

    // Clear coverage: the tagged `clear` override passes through unchanged.
    await client.mobTurnStart("mob-1", "worker-1", "continue", {
      selfHostedServerId: "local-b",
      providerParams: { action: "clear" },
      authBinding: { action: "clear" },
    });
    assert.deepEqual(calls[0].params, {
      mob_id: "mob-1",
      agent_identity: "worker-1",
      prompt: "continue",
      self_hosted_server_id: "local-b",
      provider_params: { action: "clear" },
      auth_binding: { action: "clear" },
    });

    // Inherit coverage: omitted -> the field is omitted on the wire.
    await client.mobTurnStart("mob-1", "worker-1", "continue");
    assert.equal(calls[1].params.provider_params, undefined);
    assert.equal(calls[1].params.auth_binding, undefined);
  });

  it("rejects malformed mob spawn_many result envelopes", async () => {
    const malformedResponses = [
      { results: [{ ok: true, agent_identity: "worker-1", member_ref: "ref-worker-1" }] },
      { results: [{ status: "spawned" }] },
      {
        results: [
          {
            status: "ok",
            result: { agent_identity: "worker-1", member_ref: "ref-worker-1" },
          },
        ],
      },
      { results: [{ status: "spawned", result: { agent_identity: "worker-1" } }] },
      { results: [{ status: "failed", result: { message: "profile missing" } }] },
      {
        results: [{
          status: "failed",
          result: { cause: "future_failure", message: "profile missing" },
        }],
      },
      { results: [{ status: "failed", result: { message: "" } }] },
      {
        results: [{
          status: "spawned",
          result: { agent_identity: "worker-1", member_ref: "ref-worker-1" },
          ok: true,
        }],
      },
      {
        results: [{
          status: "failed",
          result: { cause: "profile_not_found", message: "profile missing" },
          error: "legacy profile missing",
        }],
      },
      {
        results: [{
          status: "spawned",
          result: { agent_identity: "worker-1", member_ref: "ref-worker-1", ok: true },
        }],
      },
      {
        results: [{
          status: "failed",
          result: {
            cause: "profile_not_found",
            message: "profile missing",
            error: "legacy profile missing",
          },
        }],
      },
      {},
    ];

    for (const response of malformedResponses) {
      const client = new MeerkatClient();
      client.request = async () => response;

      await assert.rejects(
        () => client.spawnMobMembers("mob-1", [{ profile: "worker", agentIdentity: "worker-1" }]),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          String(error.message).includes("mob/spawn_many"),
      );
    }
  });

  it("builds mob turn_start params against the generated contract shape", () => {
    const clientSource = fs.readFileSync(
      new URL("../src/client.ts", import.meta.url),
      "utf8",
    );
    const helperStart = clientSource.indexOf("function mobTurnStartPayload(");
    const helperEnd = clientSource.indexOf("\n}\n", helperStart);
    assert.notEqual(helperStart, -1, "mobTurnStartPayload helper should exist");
    assert.notEqual(helperEnd, -1, "mobTurnStartPayload helper should have a body");
    const helperSource = clientSource.slice(helperStart, helperEnd);

    assert.match(helperSource, /\): MobTurnStartParams \{/);
    assert.match(helperSource, /const payload: MobTurnStartParams = \{/);
    assert.doesNotMatch(helperSource, /Record<string, unknown>/);
  });

  it("returns identity-native mob member listings", async () => {
    const client = new MeerkatClient();
    const expectedRef = makeMemberRef("mob-1", "worker-1");
    client.request = async (method) => {
      if (method === "mob/members") {
        // Canonical wire field is `role` (MobMemberListEntryWire.role); the
        // SDK no longer accepts phantom `profile`/`profile_name` aliases.
        return {
          members: [
            {
              agent_identity: "worker-1",
              member_ref: expectedRef,
              role: "worker",
            },
          ],
        };
      }
      throw new Error(`unexpected method ${method}`);
    };

    const members = await client.listMobMembers("mob-1");

    assert.equal(members.length, 1);
    assert.equal(members[0].agentIdentity, "worker-1");
    assert.equal(members[0].memberRef, expectedRef);
    assert.equal(members[0].profile, "worker");
    assert.equal(members[0].agentRuntimeId, undefined);
    assert.equal(members[0].fenceToken, undefined);
  });

  it("normalizes and parses batched mob member wiring", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return {
        requested: params.edges.length,
        wired: [{ a: "lead-1", b: "reviewer-1" }],
        already_wired: [{ a: "lead-1", b: "writer-1" }],
      };
    };

    const result = await client.mobWireMembersBatch("mob-1", [
      ["lead-1", "reviewer-1"],
      { a: "lead-1", b: "writer-1" },
    ]);

    assert.deepEqual(calls, [
      {
        method: "mob/wire_members_batch",
        params: {
          mob_id: "mob-1",
          edges: [
            { a: "lead-1", b: "reviewer-1" },
            { a: "lead-1", b: "writer-1" },
          ],
        },
      },
    ]);
    assert.deepEqual(result, {
      requested: 2,
      wired: [{ a: "lead-1", b: "reviewer-1" }],
      alreadyWired: [{ a: "lead-1", b: "writer-1" }],
    });
  });

  it("routes Mob.wireMembersBatch through the parent client", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return { requested: 1, wired: [{ a: "a", b: "b" }], already_wired: [] };
    };
    const mob = new Mob(client, "mob-1");

    const result = await mob.wireMembersBatch([["a", "b"]]);

    assert.equal(calls[0].method, "mob/wire_members_batch");
    assert.deepEqual(calls[0].params, { mob_id: "mob-1", edges: [{ a: "a", b: "b" }] });
    assert.deepEqual(result.wired, [{ a: "a", b: "b" }]);
  });

  it("uses canonical role_name for helper APIs while accepting profileName alias", async () => {
    const client = new MeerkatClient();
    const calls = [];
    const expectedRef = makeMemberRef("mob-1", "generated-helper");
    client.request = async (method, params) => {
      calls.push({ method, params });
      const agentIdentity = params.agent_identity ?? "generated-helper";
      return helperWireResult(agentIdentity);
    };

    const spawnByRole = await client.spawnMobHelper("mob-1", "help", {
      ...helperOptions,
      roleName: "worker",
      modelOverride: "gpt-5.6-sol",
    });
    const spawnByProfile = await client.spawnMobHelper("mob-1", "help", { ...helperOptions, profileName: "legacy-worker" });
    const forkByRole = await client.forkMobHelper("mob-1", "a", "help", {
      ...helperOptions,
      roleName: "worker",
      modelOverride: "claude-opus-4-8",
    });
    const forkByProfile = await client.forkMobHelper("mob-1", "a", "help", { ...helperOptions, profileName: "legacy-worker" });

    assert.equal(calls[0].params.role_name, "worker");
    assert.equal(calls[0].params.model_override, "gpt-5.6-sol");
    assert.equal(calls[0].params.result_label, "summary");
    assert.equal(calls[0].params.max_text_bytes, 4096);
    assert.equal(calls[1].params.role_name, "legacy-worker");
    assert.equal(calls[2].params.role_name, "worker");
    assert.equal(calls[2].params.model_override, "claude-opus-4-8");
    assert.equal(calls[3].params.role_name, "legacy-worker");
    // App-facing helper receipts expose only `member_ref`; binding-era
    // `agent_runtime_id` / `fence_token` are retired per dogma #10.
    assert.equal(spawnByRole.memberRef, expectedRef);
    assert.equal(spawnByProfile.memberRef, expectedRef);
    assert.equal(forkByRole.memberRef, expectedRef);
    assert.equal(forkByProfile.memberRef, expectedRef);
    assert.deepEqual(spawnByRole.boundedResult, {
      label: "summary",
      status: "completed",
      text: "ok",
    });
    assert.equal(spawnByRole.output, "ok");
    assert.equal(spawnByRole.sessionId, "session-generated-helper");
    assert.deepEqual(spawnByRole.usage, { inputTokens: 2, outputTokens: 1 });
    assert.equal(spawnByRole.turns, 1);
    assert.equal(spawnByRole.toolCalls, 0);
    assert.equal(spawnByRole.retirementError, undefined);
    assert.equal(spawnByRole.agentRuntimeId, undefined);
    assert.equal(spawnByRole.fenceToken, undefined);
    assert.equal(forkByRole.agentRuntimeId, undefined);
    assert.equal(forkByRole.fenceToken, undefined);
  });

  it("rejects helper receipts missing runtime-owned agent identity", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      output: "ok",
      tokens_used: 1,
      member_ref: makeMemberRef("mob-1", "caller-requested"),
    });

    await assert.rejects(
      () => client.spawnMobHelper("mob-1", "help", { ...helperOptions, agentIdentity: "caller-requested" }),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("missing agent_identity"),
    );
    await assert.rejects(
      () => client.forkMobHelper("mob-1", "source", "help", { ...helperOptions, agentIdentity: "caller-requested" }),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("missing agent_identity"),
    );
  });

  it("rejects helper receipts missing tokens_used instead of fabricating 0", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      output: "ok",
      agent_identity: "helper-1",
      member_ref: makeMemberRef("mob-1", "helper-1"),
    });

    await assert.rejects(
      () => client.spawnMobHelper("mob-1", "help", helperOptions),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        /missing tokens_used/.test(String(error.message)),
    );
    await assert.rejects(
      () => client.forkMobHelper("mob-1", "source", "help", helperOptions),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        /missing tokens_used/.test(String(error.message)),
    );
  });

  it("requires every exact helper-result field while keeping retirement_error optional", async () => {
    const client = new MeerkatClient();
    for (const field of [
      "output",
      "bounded_result",
      "session_id",
      "usage",
      "turns",
      "tool_calls",
    ]) {
      client.request = async () => {
        const result = helperWireResult();
        delete result[field];
        return result;
      };
      await assert.rejects(
        () => client.spawnMobHelper("mob-1", "help", helperOptions),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
        `${field} must be required`,
      );
    }

    client.request = async () => helperWireResult("generated-helper", {
      retirement_error: "retirement delayed",
    });
    const result = await client.spawnMobHelper("mob-1", "help", helperOptions);
    assert.equal(result.retirementError, "retirement delayed");
  });

  it("rejects helper receipts with a fractional/negative tokens_used (wire u64)", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      output: "ok",
      tokens_used: -3.5,
      agent_identity: "helper-1",
      member_ref: makeMemberRef("mob-1", "helper-1"),
    });

    await assert.rejects(
      () => client.spawnMobHelper("mob-1", "help", helperOptions),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        /tokens_used must be a non-negative integer/.test(String(error.message)),
    );
    await assert.rejects(
      () => client.forkMobHelper("mob-1", "source", "help", helperOptions),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        /tokens_used must be a non-negative integer/.test(String(error.message)),
    );
  });

  it("accepts the largest lossless u64 projection and rejects the first unsafe integer", async () => {
    const client = new MeerkatClient();
    let tokensUsed = Number.MAX_SAFE_INTEGER;
    client.request = async () => helperWireResult("helper-1", { tokens_used: tokensUsed });

    const result = await client.spawnMobHelper("mob-1", "help", helperOptions);
    assert.equal(result.tokensUsed, Number.MAX_SAFE_INTEGER);

    tokensUsed = 2 ** 53;
    await assert.rejects(
      () => client.spawnMobHelper("mob-1", "help", helperOptions),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        /tokens_used must be a non-negative integer/.test(String(error.message)),
    );
  });
});

describe("Mob kickoff wait wrappers", () => {
  it("waitMobKickoff/wait_mob_kickoff/mob.waitForKickoffComplete preserve canonical call shape", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return {
        members: [
          {
            agent_identity: "lead",
            agent_runtime_id: { identity: "lead", generation: 1 },
            fence_token: 1,
            status: "active",
            tokens_used: 42,
            is_final: false,
          },
        ],
      };
    };

    const direct = await client.waitMobKickoff("mob-1", {
      memberIds: ["lead", "writer"],
      timeoutMs: 1234,
    });
    const legacy = await client.wait_mob_kickoff("mob-1", {
      memberIds: ["lead"],
    });
    const mob = new Mob(client, "mob-1");
    const fromHandle = await mob.waitForKickoffComplete({ timeoutMs: 99 });

    assert.equal(calls.length, 3);
    assert.deepEqual(calls.map((call) => call.method), [
      "mob/wait_kickoff",
      "mob/wait_kickoff",
      "mob/wait_kickoff",
    ]);
    assert.deepEqual(calls[0].params, {
      mob_id: "mob-1",
      member_ids: ["lead", "writer"],
      timeout_ms: 1234,
    });
    assert.deepEqual(calls[1].params, {
      mob_id: "mob-1",
      member_ids: ["lead"],
    });
    assert.deepEqual(calls[2].params, {
      mob_id: "mob-1",
      timeout_ms: 99,
    });
    assert.equal(direct[0].agentIdentity, "lead");
    assert.equal(direct[0].agentRuntimeId, undefined);
    assert.equal(direct[0].fenceToken, undefined);
    assert.equal(direct[0].tokensUsed, 42);
    assert.equal(direct[0].status, "active");
    assert.equal(legacy[0].agentIdentity, "lead");
    assert.equal(legacy[0].agentRuntimeId, undefined);
    assert.equal(fromHandle[0].agentIdentity, "lead");
    assert.equal(fromHandle[0].agentRuntimeId, undefined);
  });
});

describe("Mob decoder strictness", () => {
  it("rejects malformed canonical member progress snapshots", async () => {
    const malformed = [
      { run_state: "idle" },
      {
        run_state: "running",
        in_flight_work: 0,
        last_progress_at_ms: 1,
        last_progress_event: "unchanged",
        health: "healthy",
      },
      {
        run_state: "idle",
        in_flight_work: -1,
        last_progress_at_ms: 1,
        last_progress_event: "unchanged",
        health: "healthy",
      },
      {
        run_state: "idle",
        in_flight_work: 0,
        last_progress_at_ms: 1,
        last_progress_event: "legacy",
        health: "healthy",
      },
      {
        run_state: "idle",
        in_flight_work: 0,
        last_progress_at_ms: 1,
        last_progress_event: "unchanged",
        health: "healthy",
        legacy_health_state: "green",
      },
    ];

    for (const progress of malformed) {
      const client = new MeerkatClient();
      client.request = async () => ({
        status: "active",
        member_ref: makeMemberRef("mob-1", "worker-1"),
        tokens_used: 0,
        is_final: false,
        progress,
      });
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    }
  });

  it("rejects missing mob status instead of fabricating unknown", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({ mob_id: "mob-1" });

    await assert.rejects(
      () => client.mobStatus("mob-1"),
      /missing status/,
    );
  });

  it("rejects malformed wait member snapshots instead of fabricating booleans", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      members: [
        {
          agent_identity: "lead",
          status: "active",
          tokens_used: 42,
        },
      ],
    });

    await assert.rejects(
      () => client.waitMobReady("mob-1"),
      /is_final must be boolean/,
    );
  });

  it("parses tri-state peer_connectivity in wait member snapshots", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      members: [
        {
          agent_identity: "lead",
          status: "active",
          tokens_used: 42,
          is_final: false,
          peer_connectivity: {
            status: "known",
            snapshot: {
              reachable_peer_count: 1,
              unknown_peer_count: 0,
              unreachable_peers: [],
            },
          },
        },
        {
          agent_identity: "writer",
          status: "active",
          tokens_used: 7,
          is_final: false,
          peer_connectivity: { status: "probe_timed_out" },
        },
      ],
    });

    for (const wait of [
      () => client.waitMobKickoff("mob-1"),
      () => client.waitMobReady("mob-1"),
    ]) {
      const members = await wait();
      assert.deepEqual(members[0].peerConnectivity, {
        status: "known",
        snapshot: {
          reachablePeerCount: 1,
          unknownPeerCount: 0,
          unreachablePeers: [],
        },
      });
      assert.deepEqual(members[1].peerConnectivity, {
        status: "probe_timed_out",
      });
    }
  });

  it("rejects unknown peer_connectivity tags in wait member snapshots", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      members: [
        {
          agent_identity: "lead",
          status: "active",
          tokens_used: 42,
          is_final: false,
          peer_connectivity: { status: "half-open" },
        },
      ],
    });

    await assert.rejects(
      () => client.waitMobKickoff("mob-1"),
      /unknown peer_connectivity status/,
    );
    await assert.rejects(
      () => client.waitMobReady("mob-1"),
      /unknown peer_connectivity status/,
    );
  });

  it("rejects a fractional/negative tokens_used in wait member snapshots (wire u64)", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      members: [
        {
          agent_identity: "lead",
          status: "active",
          tokens_used: -3.5,
          is_final: false,
        },
      ],
    });

    await assert.rejects(
      () => client.waitMobKickoff("mob-1"),
      /tokens_used must be a non-negative integer/,
    );
    await assert.rejects(
      () => client.waitMobReady("mob-1"),
      /tokens_used must be a non-negative integer/,
    );
  });

  it("rejects a fractional reachable_peer_count in wait member snapshots (wire usize)", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      members: [
        {
          agent_identity: "lead",
          status: "active",
          tokens_used: 42,
          is_final: false,
          peer_connectivity: {
            status: "known",
            snapshot: {
              reachable_peer_count: 1.5,
              unknown_peer_count: 0,
              unreachable_peers: [],
            },
          },
        },
      ],
    });

    await assert.rejects(
      () => client.waitMobKickoff("mob-1"),
      /reachable_peer_count must be a non-negative integer/,
    );
    await assert.rejects(
      () => client.waitMobReady("mob-1"),
      /reachable_peer_count must be a non-negative integer/,
    );
  });
});

describe("Mob surface fail-closed status parsing (DOGMA Rule 6)", () => {
  // SITE 1 — listMobs: lifecycle status is require-present-non-empty-string.
  describe("listMobs", () => {
    function mobListClient(response) {
      const client = new MeerkatClient();
      // listMobs gates on the "mob" capability; force it on for the unit path.
      client.hasCapability = () => true;
      client.request = async () => response;
      return client;
    }

    it("parses a present lifecycle status", async () => {
      const client = mobListClient({
        mobs: [{ mob_id: "mob-1", status: "running" }],
      });
      const mobs = await client.listMobs();
      assert.equal(mobs.length, 1);
      assert.equal(mobs[0].mobId, "mob-1");
      assert.equal(mobs[0].status, "running");
      assert.equal(
        Object.hasOwn(mobs[0], "failure"),
        false,
        "a mob whose actor runs is listed without a failure",
      );
    });

    it("keeps a stopped mob's typed failure next to its last phase", async () => {
      const client = mobListClient({
        mobs: [
          {
            mob_id: "mob-1",
            status: "Running",
            failure: {
              cause: "internal",
              message: "the mob's actor stopped",
              code: "INTERNAL_ERROR",
              structured_data: { kind: "durability_fail_stop" },
            },
          },
        ],
      });
      const mobs = await client.listMobs();
      assert.equal(mobs[0].status, "Running");
      assert.deepEqual(mobs[0].failure, {
        cause: "internal",
        message: "the mob's actor stopped",
        code: "INTERNAL_ERROR",
        structuredData: { kind: "durability_fail_stop" },
      });
    });

    it("rejects a failure without its cause", async () => {
      const client = mobListClient({
        mobs: [{ mob_id: "mob-1", status: "Running", failure: { message: "stopped" } }],
      });
      await assert.rejects(
        () => client.listMobs(),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /failure: missing cause/.test(String(error.message)),
      );
    });

    it("rejects an absent status instead of coalescing to empty string", async () => {
      const client = mobListClient({ mobs: [{ mob_id: "mob-1" }] });
      await assert.rejects(
        () => client.listMobs(),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /missing status/.test(String(error.message)),
      );
    });

    it("rejects an empty status string", async () => {
      const client = mobListClient({ mobs: [{ mob_id: "mob-1", status: "" }] });
      await assert.rejects(
        () => client.listMobs(),
        (error) =>
          error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    });

    it("rejects a missing mobs envelope instead of coalescing to empty success", async () => {
      const client = mobListClient({});
      await assert.rejects(
        () => client.listMobs(),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /mob\/list/.test(String(error.message)),
      );
    });

    it("rejects a non-array mobs envelope", async () => {
      const client = mobListClient({ mobs: "nope" });
      await assert.rejects(
        () => client.listMobs(),
        (error) =>
          error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    });
  });

  // SITE 2 — mobStatus: require record + non-empty status + non-empty mob_id;
  // no Object.keys(...)[0] enum-key reconstruction.
  describe("mobStatus", () => {
    function mobStatusClient(response) {
      const client = new MeerkatClient();
      client.request = async () => response;
      return client;
    }

    it("parses a present lifecycle status", async () => {
      const client = mobStatusClient({ mob_id: "mob-1", status: "running" });
      const result = await client.mobStatus("mob-1");
      assert.equal(result.mobId, "mob-1");
      assert.equal(result.status, "running");
    });

    it("rejects an absent status (no enum-key reconstruction)", async () => {
      const client = mobStatusClient({ mob_id: "mob-1" });
      await assert.rejects(
        () => client.mobStatus("mob-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /missing status/.test(String(error.message)),
      );
    });

    it("does NOT reconstruct status from an externally-tagged enum object", async () => {
      // Old permissive behavior fabricated status via Object.keys(obj)[0].
      const client = mobStatusClient({
        mob_id: "mob-1",
        status: { DisabledByPolicy: { description: "nope" } },
      });
      await assert.rejects(
        () => client.mobStatus("mob-1"),
        (error) =>
          error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    });

    it("rejects an absent mob_id", async () => {
      const client = mobStatusClient({ status: "running" });
      await assert.rejects(
        () => client.mobStatus("mob-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /missing mob_id/.test(String(error.message)),
      );
    });
  });

  // SITE 3 — listMobMembers: profile derives from `role` only; member status,
  // when present, is enum-validated.
  describe("listMobMembers", () => {
    function membersClient(members) {
      const client = new MeerkatClient();
      client.request = async () => ({ members });
      return client;
    }

    it("rejects a member missing role (no phantom profile/profile_name aliases)", async () => {
      const ref = makeMemberRef("mob-1", "worker-1");
      const client = membersClient([
        { agent_identity: "worker-1", member_ref: ref, profile: "worker" },
      ]);
      await assert.rejects(
        () => client.listMobMembers("mob-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /missing role/.test(String(error.message)),
      );
    });

    it("parses a present member status against the closed enum", async () => {
      const ref = makeMemberRef("mob-1", "worker-1");
      const client = membersClient([
        {
          agent_identity: "worker-1",
          member_ref: ref,
          role: "worker",
          status: "retiring",
        },
      ]);
      const members = await client.listMobMembers("mob-1");
      assert.equal(members[0].profile, "worker");
      assert.equal(members[0].status, "retiring");
    });

    it("rejects a non-variant member status string", async () => {
      const ref = makeMemberRef("mob-1", "worker-1");
      const client = membersClient([
        {
          agent_identity: "worker-1",
          member_ref: ref,
          role: "worker",
          status: "definitely-not-a-variant",
        },
      ]);
      await assert.rejects(
        () => client.listMobMembers("mob-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /invalid member status/.test(String(error.message)),
      );
    });

    it("rejects malformed (non-object) member entries instead of skipping them", async () => {
      const client = membersClient(["not-an-object"]);
      await assert.rejects(
        () => client.listMobMembers("mob-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE",
      );
    });

    it("rejects a missing members collection instead of returning empty success", async () => {
      const client = new MeerkatClient();
      client.request = async () => ({});
      await assert.rejects(
        () => client.listMobMembers("mob-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /expected array/.test(String(error.message)),
      );
    });
  });

  // Malformed kickoff/ready member collections are contract violations and
  // must raise — never be silently collapsed into empty success.
  describe("waitMobKickoff/waitMobReady malformed collections", () => {
    for (const [label, invoke] of [
      ["waitMobKickoff", (client) => client.waitMobKickoff("mob-1")],
      ["waitMobReady", (client) => client.waitMobReady("mob-1")],
    ]) {
      it(`${label} rejects a missing members collection`, async () => {
        const client = new MeerkatClient();
        client.request = async () => ({});
        await assert.rejects(
          () => invoke(client),
          (error) =>
            error instanceof MeerkatError &&
            error.code === "INVALID_RESPONSE" &&
            /expected array/.test(String(error.message)),
        );
      });

      it(`${label} rejects malformed member entries`, async () => {
        const client = new MeerkatClient();
        client.request = async () => ({ members: [42] });
        await assert.rejects(
          () => invoke(client),
          (error) =>
            error instanceof MeerkatError &&
            error.code === "INVALID_RESPONSE",
        );
      });
    }
  });

  // SITE 4 — respawnMobMember: status must be present and in the closed set;
  // never default to "completed".
  describe("respawnMobMember", () => {
    function respawnClient(response) {
      const client = new MeerkatClient();
      client.request = async () => response;
      return client;
    }

    const receipt = {
      member_ref: makeMemberRef("mob-1", "worker-1"),
      identity: "worker-1",
    };

    it("parses a valid completed status", async () => {
      const client = respawnClient({ status: "completed", receipt });
      const result = await client.respawnMobMember("mob-1", "worker-1");
      assert.equal(result.status, "completed");
      assert.equal(result.receipt.memberRef, receipt.member_ref);
    });

    it("parses a valid topology_restore_failed status", async () => {
      const client = respawnClient({
        status: "topology_restore_failed",
        receipt,
        failed_peer_ids: ["peer-9"],
      });
      const result = await client.respawnMobMember("mob-1", "worker-1");
      assert.equal(result.status, "topology_restore_failed");
      assert.deepEqual(result.failedPeerIds, ["peer-9"]);
    });

    it("rejects an absent status instead of defaulting to completed", async () => {
      const client = respawnClient({ receipt });
      await assert.rejects(
        () => client.respawnMobMember("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /missing status|status/.test(String(error.message)),
      );
    });

    it("rejects an out-of-set status (no collapse to completed)", async () => {
      const client = respawnClient({ status: "weird", receipt });
      await assert.rejects(
        () => client.respawnMobMember("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /invalid status/.test(String(error.message)),
      );
    });
  });

  // SITE 5 — mobMemberStatus: member status is enum-validated; "unknown" is a
  // valid runtime variant but must NOT be fabricated on absence. All wire-
  // required fields (member_ref, tokens_used, is_final) fail closed.
  describe("mobMemberStatus", () => {
    const memberRef = makeMemberRef("mob-1", "worker-1");

    function memberStatusClient(response) {
      const client = new MeerkatClient();
      client.request = async () => response;
      return client;
    }

    function validResponse(overrides = {}) {
      return {
        status: "active",
        member_ref: memberRef,
        tokens_used: 0,
        is_final: false,
        ...overrides,
      };
    }

    for (const variant of ["active", "retiring", "broken", "completed", "unknown"]) {
      it(`accepts the valid member status variant '${variant}'`, async () => {
        const client = memberStatusClient(validResponse({ status: variant }));
        const result = await client.mobMemberStatus("mob-1", "worker-1");
        assert.equal(result.status, variant);
      });
    }

    for (const marker of [
      "observation_deadline",
      "read_failed",
      "session_absent",
      "not_observed_while_retiring",
      "store_refused",
    ]) {
      it(`surfaces the typed preview_unavailable marker '${marker}'`, async () => {
        const client = memberStatusClient(validResponse({ preview_unavailable: marker }));
        const result = await client.mobMemberStatus("mob-1", "worker-1");
        assert.equal(result.previewUnavailable, marker);
        assert.equal(result.outputPreview, undefined);
      });
    }

    it("omits previewUnavailable when the wire omits or nulls it", async () => {
      for (const response of [validResponse(), validResponse({ preview_unavailable: null })]) {
        const result = await memberStatusClient(response).mobMemberStatus("mob-1", "worker-1");
        assert.equal(Object.prototype.hasOwnProperty.call(result, "previewUnavailable"), false);
      }
    });

    // The marker is advisory and its vocabulary may grow: a reason this SDK
    // does not know is surfaced, not refused.
    it("reads a preview_unavailable this SDK does not know as { unknown }", async () => {
      const client = memberStatusClient(validResponse({ preview_unavailable: "stale" }));
      const result = await client.mobMemberStatus("mob-1", "worker-1");
      assert.deepEqual(result.previewUnavailable, { unknown: "stale" });
      assert.equal(result.outputPreview, undefined);
    });

    it("rejects a preview_unavailable that is not a string", async () => {
      for (const malformed of [{ kind: "observation_deadline" }, 42, true]) {
        const client = memberStatusClient(validResponse({ preview_unavailable: malformed }));
        await assert.rejects(
          () => client.mobMemberStatus("mob-1", "worker-1"),
          (error) =>
            error instanceof MeerkatError &&
            error.code === "INVALID_RESPONSE" &&
            /preview_unavailable/.test(String(error.message)),
        );
      }
    });

    it("carries preview_unavailable on wait_kickoff and wait_ready members", async () => {
      const client = new MeerkatClient();
      client.request = async () => ({
        members: [
          {
            agent_identity: "lead",
            status: "active",
            tokens_used: 0,
            is_final: false,
            preview_unavailable: "observation_deadline",
          },
          { agent_identity: "writer", status: "active", tokens_used: 7, is_final: false },
          {
            agent_identity: "reviewer",
            status: "active",
            tokens_used: 0,
            is_final: false,
            preview_unavailable: "a_newer_reason",
          },
        ],
      });
      for (const members of [
        await client.waitMobKickoff("mob-1"),
        await client.waitMobReady("mob-1"),
      ]) {
        assert.equal(members[0].previewUnavailable, "observation_deadline");
        assert.equal(Object.prototype.hasOwnProperty.call(members[1], "previewUnavailable"), false);
        assert.deepEqual(members[2].previewUnavailable, { unknown: "a_newer_reason" });
      }
    });

    for (const hookCall of [
      "select_destination",
      "select_agent_mandate",
      "prepare_member_surface",
      "verify_member_surface",
    ]) {
      it(`surfaces the registration_refusal hook call '${hookCall}'`, async () => {
        const client = memberStatusClient(
          validResponse({ status: "broken", registration_refusal: hookCall }),
        );
        const result = await client.mobMemberStatus("mob-1", "worker-1");
        assert.equal(result.registrationRefusal, hookCall);
        assert.equal(result.status, "broken");
      });
    }

    it("omits registrationRefusal when the wire omits or nulls it", async () => {
      for (const response of [validResponse(), validResponse({ registration_refusal: null })]) {
        const result = await memberStatusClient(response).mobMemberStatus("mob-1", "worker-1");
        assert.equal(Object.prototype.hasOwnProperty.call(result, "registrationRefusal"), false);
      }
    });

    it("rejects a registration_refusal outside the closed vocabulary", async () => {
      for (const refusal of ["SelectDestination", { kind: "select_destination" }]) {
        const client = memberStatusClient(
          validResponse({ status: "broken", registration_refusal: refusal }),
        );
        await assert.rejects(
          () => client.mobMemberStatus("mob-1", "worker-1"),
          (error) =>
            error instanceof MeerkatError &&
            error.code === "INVALID_RESPONSE" &&
            /registration_refusal/.test(String(error.message)),
        );
      }
    });

    it("carries registration_refusal on wait_kickoff and wait_ready members", async () => {
      const client = new MeerkatClient();
      client.request = async () => ({
        members: [
          {
            agent_identity: "lead",
            status: "broken",
            tokens_used: 0,
            is_final: false,
            registration_refusal: "select_destination",
          },
          { agent_identity: "writer", status: "active", tokens_used: 7, is_final: false },
        ],
      });
      for (const members of [
        await client.waitMobKickoff("mob-1"),
        await client.waitMobReady("mob-1"),
      ]) {
        assert.equal(members[0].registrationRefusal, "select_destination");
        assert.equal(Object.prototype.hasOwnProperty.call(members[1], "registrationRefusal"), false);
      }
    });

    for (const restore of ["startup_binding", "cleanup_delivery"]) {
      for (const cause of [
        "served_elsewhere",
        "hosting_unavailable",
        "durable_tail_unprovable",
        "store_unavailable",
        "store_unreadable",
      ]) {
        it(`surfaces custody_deferred ${restore}/${cause}`, async () => {
          const client = memberStatusClient(
            validResponse({ status: "broken", custody_deferred: { restore, cause } }),
          );
          const result = await client.mobMemberStatus("mob-1", "worker-1");
          assert.deepEqual(result.custodyDeferred, { restore, cause });
          assert.equal(result.status, "broken");
        });
      }
    }

    it("omits custodyDeferred when the wire omits or nulls it", async () => {
      for (const response of [validResponse(), validResponse({ custody_deferred: null })]) {
        const result = await memberStatusClient(response).mobMemberStatus("mob-1", "worker-1");
        assert.equal(Object.prototype.hasOwnProperty.call(result, "custodyDeferred"), false);
      }
    });

    it("rejects a malformed custody_deferred", async () => {
      for (const deferral of [
        "startup_binding",
        ["startup_binding"],
        { restore: 7, cause: "served_elsewhere" },
        { restore: "startup_binding", cause: { kind: "busy" } },
        { cause: "served_elsewhere" },
      ]) {
        const client = memberStatusClient(
          validResponse({ status: "broken", custody_deferred: deferral }),
        );
        await assert.rejects(
          () => client.mobMemberStatus("mob-1", "worker-1"),
          (error) =>
            error instanceof MeerkatError &&
            error.code === "INVALID_RESPONSE" &&
            /custody_deferred/.test(String(error.message)),
        );
      }
    });

    it("reads an unknown custody_deferred restore as unknown", async () => {
      const client = memberStatusClient(
        validResponse({
          status: "broken",
          custody_deferred: { restore: "warm_handoff", cause: "served_elsewhere" },
        }),
      );
      const result = await client.mobMemberStatus("mob-1", "worker-1");
      assert.deepEqual(result.custodyDeferred, {
        restore: { unknown: "warm_handoff" },
        cause: "served_elsewhere",
      });
    });

    it("reads an unknown custody_deferred cause as unknown", async () => {
      const client = memberStatusClient(
        validResponse({
          status: "broken",
          custody_deferred: { restore: "startup_binding", cause: "quota_paused" },
        }),
      );
      const result = await client.mobMemberStatus("mob-1", "worker-1");
      assert.deepEqual(result.custodyDeferred, {
        restore: "startup_binding",
        cause: { unknown: "quota_paused" },
      });
    });

    it("ignores a custody_deferred field it does not know", async () => {
      const client = memberStatusClient(
        validResponse({
          status: "broken",
          custody_deferred: { restore: "startup_binding", cause: "served_elsewhere", attempts: 2 },
        }),
      );
      const result = await client.mobMemberStatus("mob-1", "worker-1");
      assert.deepEqual(result.custodyDeferred, {
        restore: "startup_binding",
        cause: "served_elsewhere",
      });
    });

    it("reads an unknown custody_deferral on wait_kickoff and wait_ready members", async () => {
      const client = new MeerkatClient();
      client.request = async () => ({
        members: [
          {
            agent_identity: "lead",
            status: "broken",
            tokens_used: 0,
            is_final: false,
            custody_deferred: { restore: "warm_handoff", cause: "quota_paused" },
          },
        ],
      });
      for (const members of [
        await client.waitMobKickoff("mob-1"),
        await client.waitMobReady("mob-1"),
      ]) {
        assert.deepEqual(members[0].custodyDeferred, {
          restore: { unknown: "warm_handoff" },
          cause: { unknown: "quota_paused" },
        });
      }
    });

    it("carries custody_deferred on wait_kickoff and wait_ready members", async () => {
      const deferral = { restore: "startup_binding", cause: "served_elsewhere" };
      const client = new MeerkatClient();
      client.request = async () => ({
        members: [
          {
            agent_identity: "lead",
            status: "broken",
            tokens_used: 0,
            is_final: false,
            custody_deferred: deferral,
          },
          { agent_identity: "writer", status: "active", tokens_used: 7, is_final: false },
        ],
      });
      for (const members of [
        await client.waitMobKickoff("mob-1"),
        await client.waitMobReady("mob-1"),
      ]) {
        assert.deepEqual(members[0].custodyDeferred, deferral);
        assert.equal(Object.prototype.hasOwnProperty.call(members[1], "custodyDeferred"), false);
      }
    });

    it("rejects an absent status instead of fabricating 'unknown'", async () => {
      const response = validResponse();
      delete response.status;
      const client = memberStatusClient(response);
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    });

    it("rejects a non-variant status string", async () => {
      const client = memberStatusClient(validResponse({ status: "halfbaked" }));
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    });

    it("surfaces the runtime-owned member_ref round-trip", async () => {
      const client = memberStatusClient(validResponse());
      const result = await client.mobMemberStatus("mob-1", "worker-1");
      assert.equal(result.memberRef, memberRef);
    });

    it("rejects an absent member_ref instead of synthesizing the handle", async () => {
      const response = validResponse();
      delete response.member_ref;
      const client = memberStatusClient(response);
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /missing member_ref/.test(String(error.message)),
      );
    });

    it("rejects an empty member_ref", async () => {
      const client = memberStatusClient(validResponse({ member_ref: "" }));
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /missing member_ref/.test(String(error.message)),
      );
    });

    it("rejects an absent tokens_used instead of fabricating 0", async () => {
      const response = validResponse();
      delete response.tokens_used;
      const client = memberStatusClient(response);
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /missing tokens_used/.test(String(error.message)),
      );
    });

    it("rejects an absent is_final instead of fabricating false", async () => {
      const response = validResponse();
      delete response.is_final;
      const client = memberStatusClient(response);
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /is_final must be boolean/.test(String(error.message)),
      );
    });

    it("parses the tri-state peer_connectivity 'known' variant", async () => {
      const client = memberStatusClient(
        validResponse({
          peer_connectivity: {
            status: "known",
            snapshot: {
              reachable_peer_count: 2,
              unknown_peer_count: 1,
              unreachable_peers: [{ peer: "worker-2", reason: "timeout" }],
            },
          },
        }),
      );
      const result = await client.mobMemberStatus("mob-1", "worker-1");
      assert.deepEqual(result.peerConnectivity, {
        status: "known",
        snapshot: {
          reachablePeerCount: 2,
          unknownPeerCount: 1,
          unreachablePeers: [{ peer: "worker-2", reason: "timeout" }],
        },
      });
    });

    it("omits an absent unreachable peer reason instead of materializing it", async () => {
      const client = memberStatusClient(
        validResponse({
          peer_connectivity: {
            status: "known",
            snapshot: {
              reachable_peer_count: 0,
              unknown_peer_count: 0,
              unreachable_peers: [{ peer: "worker-2" }],
            },
          },
        }),
      );
      const result = await client.mobMemberStatus("mob-1", "worker-1");
      assert.deepEqual(result.peerConnectivity.snapshot.unreachablePeers, [
        { peer: "worker-2" },
      ]);
    });

    it("rejects a non-string unreachable peer reason instead of coercing", async () => {
      const client = memberStatusClient(
        validResponse({
          peer_connectivity: {
            status: "known",
            snapshot: {
              reachable_peer_count: 0,
              unknown_peer_count: 0,
              unreachable_peers: [{ peer: "worker-2", reason: 42 }],
            },
          },
        }),
      );
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /unreachable_peers entry reason must be string/.test(String(error.message)),
      );
    });

    it("rejects a fractional reachable_peer_count (wire usize)", async () => {
      const client = memberStatusClient(
        validResponse({
          peer_connectivity: {
            status: "known",
            snapshot: {
              reachable_peer_count: 1.5,
              unknown_peer_count: 0,
              unreachable_peers: [],
            },
          },
        }),
      );
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /reachable_peer_count must be a non-negative integer/.test(String(error.message)),
      );
    });

    it("rejects a negative unknown_peer_count (wire usize)", async () => {
      const client = memberStatusClient(
        validResponse({
          peer_connectivity: {
            status: "known",
            snapshot: {
              reachable_peer_count: 1,
              unknown_peer_count: -1,
              unreachable_peers: [],
            },
          },
        }),
      );
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /unknown_peer_count must be a non-negative integer/.test(String(error.message)),
      );
    });

    it("rejects a fractional/negative tokens_used (wire u64)", async () => {
      const client = memberStatusClient(validResponse({ tokens_used: -3.5 }));
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /tokens_used must be a non-negative integer/.test(String(error.message)),
      );
    });

    it("rejects a present-but-non-record kickoff instead of dropping it", async () => {
      const client = memberStatusClient(validResponse({ kickoff: "pending" }));
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /missing kickoff/.test(String(error.message)),
      );
    });

    for (const variant of ["not_applicable", "probe_timed_out"]) {
      it(`parses the tri-state peer_connectivity '${variant}' variant`, async () => {
        const client = memberStatusClient(
          validResponse({ peer_connectivity: { status: variant } }),
        );
        const result = await client.mobMemberStatus("mob-1", "worker-1");
        assert.deepEqual(result.peerConnectivity, { status: variant });
      });
    }

    it("omits peer_connectivity when the wire omits it", async () => {
      const client = memberStatusClient(validResponse());
      const result = await client.mobMemberStatus("mob-1", "worker-1");
      assert.equal(result.peerConnectivity, undefined);
    });

    it("rejects an unknown peer_connectivity tag instead of coalescing", async () => {
      const client = memberStatusClient(
        validResponse({ peer_connectivity: { status: "half-open" } }),
      );
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /unknown peer_connectivity status/.test(String(error.message)),
      );
    });

    it("rejects the legacy flat peer_connectivity shape (no status tag)", async () => {
      const client = memberStatusClient(
        validResponse({
          peer_connectivity: {
            reachable_peer_count: 2,
            unknown_peer_count: 0,
            unreachable_peers: [],
          },
        }),
      );
      await assert.rejects(
        () => client.mobMemberStatus("mob-1", "worker-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /unknown peer_connectivity status/.test(String(error.message)),
      );
    });

    it("carries kickoff and external_member per the generated field set", async () => {
      const client = memberStatusClient(
        validResponse({
          kickoff: { state: "completed" },
          external_member: { name: "remote" },
        }),
      );
      const result = await client.mobMemberStatus("mob-1", "worker-1");
      assert.deepEqual(result.kickoff, { state: "completed" });
      assert.deepEqual(result.externalMember, { name: "remote" });
    });
  });

  // SITE 6 — mobSnapshot: lifecycle status is require-present-non-empty-string.
  describe("mobSnapshot", () => {
    function snapshotClient(response) {
      const client = new MeerkatClient();
      client.request = async () => response;
      return client;
    }

    it("parses a present lifecycle status", async () => {
      const client = snapshotClient({
        mob_id: "mob-1",
        status: "running",
        members: [],
      });
      const result = await client.mobSnapshot("mob-1");
      assert.equal(result.status, "running");
    });

    it("rejects an absent status instead of fabricating 'unknown'", async () => {
      const client = snapshotClient({ mob_id: "mob-1", members: [] });
      await assert.rejects(
        () => client.mobSnapshot("mob-1"),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          /missing status/.test(String(error.message)),
      );
    });
  });

  // SITE 7 — parseAttributedMobEvent: typed source {identity, generation} +
  // role; nothing coalesced to "".
  describe("parseAttributedMobEvent", () => {
    const validEnvelope = {
      event_id: "00000000-0000-4000-8000-000000000010",
      source: { type: "session", session_id: "00000000-0000-4000-8000-000000000001" },
      seq: 7,
      timestamp_ms: 1_700_000_000_000,
      payload: { type: "text_delta", delta: "hi" },
    };

    it("projects validated identity + role from the typed source", () => {
      const event = MeerkatClient.parseAttributedMobEvent({
        source: { identity: "worker-1", generation: 2 },
        role: "worker",
        envelope: validEnvelope,
      });
      assert.equal(event.source, "worker-1");
      assert.equal(event.profile, "worker");
      assert.deepEqual(event.envelope.source, {
        type: "session",
        sessionId: "00000000-0000-4000-8000-000000000001",
      });
    });

    it("rejects a missing source instead of coalescing to empty string", () => {
      assert.throws(
        () =>
          MeerkatClient.parseAttributedMobEvent({
            role: "worker",
            envelope: validEnvelope,
          }),
        (error) =>
          error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    });

    it("rejects a non-string source (no [object Object] stringification)", () => {
      assert.throws(
        () =>
          MeerkatClient.parseAttributedMobEvent({
            source: { generation: 0 },
            role: "worker",
            envelope: validEnvelope,
          }),
        (error) =>
          error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    });

    it("rejects a non-integer / negative generation", () => {
      assert.throws(
        () =>
          MeerkatClient.parseAttributedMobEvent({
            source: { identity: "worker-1", generation: -1 },
            role: "worker",
            envelope: validEnvelope,
          }),
        (error) =>
          error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    });

    it("rejects a missing role instead of coalescing to empty string", () => {
      assert.throws(
        () =>
          MeerkatClient.parseAttributedMobEvent({
            source: { identity: "worker-1", generation: 0 },
            envelope: validEnvelope,
          }),
        (error) =>
          error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    });
  });
});

describe("Mob ready wait wrappers", () => {
  it("waitMobReady/wait_mob_ready/mob.waitForReady preserve canonical call shape", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return {
        members: [
          {
            agent_identity: "lead",
            agent_runtime_id: { identity: "lead", generation: 1 },
            fence_token: 1,
            status: "active",
            tokens_used: 42,
            is_final: false,
          },
        ],
      };
    };

    const direct = await client.waitMobReady("mob-1", {
      memberIds: ["lead", "writer"],
      timeoutMs: 1234,
    });
    const legacy = await client.wait_mob_ready("mob-1", {
      memberIds: ["lead"],
    });
    const mob = new Mob(client, "mob-1");
    const fromHandle = await mob.waitForReady({ timeoutMs: 99 });

    assert.equal(calls.length, 3);
    assert.deepEqual(calls.map((call) => call.method), [
      "mob/wait_ready",
      "mob/wait_ready",
      "mob/wait_ready",
    ]);
    assert.deepEqual(calls[0].params, {
      mob_id: "mob-1",
      member_ids: ["lead", "writer"],
      timeout_ms: 1234,
    });
    assert.deepEqual(calls[1].params, {
      mob_id: "mob-1",
      member_ids: ["lead"],
    });
    assert.deepEqual(calls[2].params, {
      mob_id: "mob-1",
      timeout_ms: 99,
    });
    assert.equal(direct[0].agentIdentity, "lead");
    assert.equal(legacy[0].agentIdentity, "lead");
    assert.equal(fromHandle[0].agentIdentity, "lead");
  });
});

describe("Live wrappers", () => {
  it("liveSendInputImage forwards the required idempotency key", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return { status: "sent" };
    };

    await client.liveSendInputImage(
      "live_channel_image",
      "image-turn-1",
      "image/png",
      "iVBORw0KGgo=",
    );

    assert.deepEqual(calls, [
      {
        method: "live/send_input",
        params: {
          channel_id: "live_channel_image",
          chunk: {
            kind: "image",
            idempotency_key: "image-turn-1",
            mime: "image/png",
            data: "iVBORw0KGgo=",
          },
        },
      },
    ]);
  });

  it("returns generated live/close result only when required fields are present", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return { status: "closed" };
    };

    const result = await client.liveClose({ channel_id: "live_channel_41" });

    assert.deepEqual(calls, [
      { method: "live/close", params: { channel_id: "live_channel_41" } },
    ]);
    assert.deepEqual(result, { status: "closed" });
  });

  it("rejects missing or unknown live/close generated status", async () => {
    const malformedResponses = [
      { closed: true },
      { status: "already_closed" },
    ];

    for (const response of malformedResponses) {
      const client = new MeerkatClient();
      client.request = async (method) => {
        assert.equal(method, "live/close");
        return response;
      };

      await assert.rejects(
        () => client.liveClose({ channel_id: "live_channel_41" }),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          String(error.message).includes("Invalid live/close response"),
      );
    }
  });

  it("returns generated live/refresh result only when required fields are present", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return { status: "queued" };
    };

    const result = await client.liveRefresh({ channel_id: "live_channel_42" });

    assert.deepEqual(calls, [
      { method: "live/refresh", params: { channel_id: "live_channel_42" } },
    ]);
    assert.deepEqual(result, { status: "queued" });
  });

  it("rejects missing or unknown live/refresh generated status", async () => {
    const malformedResponses = [
      { refresh_enqueued: true },
      { status: "applied_sync" },
    ];

    for (const response of malformedResponses) {
      const client = new MeerkatClient();
      client.request = async (method) => {
        assert.equal(method, "live/refresh");
        return response;
      };

      await assert.rejects(
        () => client.liveRefresh({ channel_id: "live_channel_43" }),
        (error) =>
          error instanceof MeerkatError &&
          error.code === "INVALID_RESPONSE" &&
          String(error.message).includes("Invalid live/refresh response"),
      );
    }
  });
});

describe("Mob member host ingress", () => {
  it("routes member sends through the canonical host member-send lane", async () => {
    const client = new MeerkatClient();
    const calls = [];
    const expectedRef = makeMemberRef("mob-1", "reviewer-1");
    client.request = async (method, params) => {
      calls.push({ method, params });
      return {
        mob_id: "mob-1",
        agent_identity: "reviewer-1",
        member_ref: expectedRef,
        handling_mode: "steer",
      };
    };

    const receipt = await new Mob(client, "mob-1").member("reviewer-1").send(
      "hello reviewer",
      {
        handlingMode: "steer",
        renderMetadata: {
          class: "peer_request",
          salience: "urgent",
        },
      },
    );

    assert.deepEqual(receipt, {
      mobId: "mob-1",
      agentIdentity: "reviewer-1",
      memberRef: expectedRef,
      handlingMode: "steer",
    });
    assert.deepEqual(calls, [
      {
        method: "mob/member_send",
        params: {
          mob_id: "mob-1",
          agent_identity: "reviewer-1",
          content: "hello reviewer",
          handling_mode: "steer",
          render_metadata: {
            class: "peer_request",
            salience: "urgent",
          },
        },
      },
    ]);
  });

  it("rejects malformed member-send receipts", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({ handling_mode: "queue" });

    await assert.rejects(
      () => new Mob(client, "mob-1").member("reviewer-1").send("hello reviewer"),
      /missing member_ref/,
    );
  });

  it("keeps the admission an unkeyed send's answer names", async () => {
    const client = new MeerkatClient();
    const admissions = [
      { session_id: "session-1", input_id: "input-1" },
      { session_id: "session-1" },
    ];
    client.request = async () => ({
      mob_id: "mob-1",
      agent_identity: "worker-1",
      member_ref: makeMemberRef("mob-1", "worker-1"),
      handling_mode: "steer",
      admission: admissions.shift(),
    });
    const member = new Mob(client, "mob-1").member("worker-1");

    const receipt = await member.send("same words", { handlingMode: "steer" });
    assert.deepEqual(receipt.admission, { sessionId: "session-1", inputId: "input-1" });
    await assert.rejects(
      () => member.send("same words", { handlingMode: "steer" }),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("invalid admission"),
    );
  });

  it("rejects member-send receipts missing runtime-owned agent identity", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      mob_id: "mob-1",
      member_ref: makeMemberRef("mob-1", "reviewer-1"),
      handling_mode: "queue",
    });

    await assert.rejects(
      () => new Mob(client, "mob-1").member("reviewer-1").send("hello reviewer"),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("missing agent_identity"),
    );
  });

  it("rejects member-send receipts missing runtime-owned mob id", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      agent_identity: "reviewer-1",
      member_ref: makeMemberRef("mob-1", "reviewer-1"),
      handling_mode: "queue",
    });

    await assert.rejects(
      () => new Mob(client, "mob-1").member("reviewer-1").send("hello reviewer"),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("missing mob_id"),
    );
  });

  it("rejects member-send receipts with mismatched runtime-owned mob id", async () => {
    const client = new MeerkatClient();
    client.request = async () => ({
      mob_id: "mob-2",
      agent_identity: "reviewer-1",
      member_ref: makeMemberRef("mob-1", "reviewer-1"),
      handling_mode: "queue",
    });

    await assert.rejects(
      () => new Mob(client, "mob-1").member("reviewer-1").send("hello reviewer"),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        String(error.message).includes("mob_id mismatch"),
    );
  });
});

// ---------------------------------------------------------------------------
// SDK fail-closed parse boundaries (DOGMA remediation rows 55/88/161/192/246/357)
// ---------------------------------------------------------------------------

describe("Member-send handling-mode parse boundary (row 357)", () => {
  it("returns the runtime-reported handling mode without substitution", async () => {
    const client = new MeerkatClient();
    const expectedRef = makeMemberRef("mob-1", "reviewer-1");
    client.request = async () => ({
      mob_id: "mob-1",
      agent_identity: "reviewer-1",
      member_ref: expectedRef,
      handling_mode: "queue",
    });

    // Client requested "steer"; runtime receipt says "queue" — the receipt wins.
    const receipt = await new Mob(client, "mob-1").member("reviewer-1").send("hi", {
      handlingMode: "steer",
    });
    assert.equal(receipt.handlingMode, "queue");
  });

  it("throws INVALID_RESPONSE on a missing handling_mode instead of substituting the requested mode", async () => {
    const client = new MeerkatClient();
    const expectedRef = makeMemberRef("mob-1", "reviewer-1");
    client.request = async () => ({
      mob_id: "mob-1",
      agent_identity: "reviewer-1",
      member_ref: expectedRef,
      // handling_mode intentionally absent
    });

    await assert.rejects(
      () => new Mob(client, "mob-1").member("reviewer-1").send("hi", { handlingMode: "queue" }),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        /handling_mode/.test(error.message),
    );
  });

  it("throws INVALID_RESPONSE on an unknown handling_mode variant", async () => {
    const client = new MeerkatClient();
    const expectedRef = makeMemberRef("mob-1", "reviewer-1");
    client.request = async () => ({
      mob_id: "mob-1",
      agent_identity: "reviewer-1",
      member_ref: expectedRef,
      handling_mode: "interrupt",
    });

    await assert.rejects(
      () => new Mob(client, "mob-1").member("reviewer-1").send("hi"),
      (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });
});

function forkCacheAvailable(ttl = "provider_default") {
  return {
    status: "available",
    fork_point: {
      message_count: 4,
      authored_cache_breakpoint: {
        provider: "openai",
        model: "gpt-5.6-sol",
        boundary: { kind: "transcript_after", message_count: 4 },
        canonical_prefix_sha256: "sha256:canonical",
        canonical_prefix_bytes: 512,
        rendered_prefix_sha256: "sha256:rendered",
        rendered_prefix_bytes: 480,
        lowered_request_provenance: {
          provider: "openai",
          encoding: "open_ai_responses_json",
          body_sha256: Array(32).fill(7),
        },
        ttl,
      },
    },
  };
}

function forkCacheUnavailable(messageCount = 1) {
  return {
    status: "unavailable",
    message_count: messageCount,
    reason: "no_authored_breakpoint_at_boundary",
  };
}

describe("Session fork result parse boundary (row 88)", () => {
  it("serializes fork-only tool policy on both fork request shapes", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return {
        source_session_id: "src-1",
        session_id: "fork-1",
        message_count: 1,
        cache_inheritance: forkCacheUnavailable(),
      };
    };
    const options = {
      runningBehavior: "reject",
      toolAccessPolicy: { type: "allow_list", value: ["grep"] },
    };

    await client.forkSessionAt("src-1", 2, options);
    await client.forkSessionReplace(
      "src-1",
      2,
      { type: "message", message: { role: "user", content: "replacement" } },
      options,
    );

    assert.deepEqual(calls[0], {
      method: "session/fork_at",
      params: {
        session_id: "src-1",
        message_index: 2,
        running_behavior: "reject",
        tool_access_policy: { type: "allow_list", value: ["grep"] },
      },
    });
    assert.equal(calls[1].method, "session/fork_replace");
    assert.deepEqual(calls[1].params.tool_access_policy, {
      type: "allow_list",
      value: ["grep"],
    });
  });

  it("parses a well-formed fork result", () => {
    const result = MeerkatClient.parseSessionForkResult({
      source_session_id: "src-1",
      session_id: "fork-1",
      session_ref: "ref-1",
      message_count: 4,
      cache_inheritance: forkCacheAvailable(),
    });
    assert.equal(result.sourceSessionId, "src-1");
    assert.equal(result.sessionId, "fork-1");
    assert.equal(result.sessionRef, "ref-1");
    assert.equal(result.messageCount, 4);
    assert.equal(result.cacheInheritance.status, "available");
    assert.equal(result.cacheInheritance.forkPoint.messageCount, 4);
    assert.equal(
      result.cacheInheritance.forkPoint.authoredCacheBreakpoint.boundary.kind,
      "transcript_after",
    );
  });

  it("parses an unavailable cache inheritance result", () => {
    const result = MeerkatClient.parseSessionForkResult({
      source_session_id: "src-1",
      session_id: "fork-1",
      message_count: 3,
      cache_inheritance: {
        status: "unavailable",
        message_count: 3,
        reason: "provider_model_mismatch",
      },
    });
    assert.deepEqual(result.cacheInheritance, {
      status: "unavailable",
      messageCount: 3,
      reason: "provider_model_mismatch",
    });
  });

  it("parses evidence authored under the 12-hour prompt-cache TTL", () => {
    // The evidence ttl is advisory: a lifetime this SDK does not know reads
    // as { unknown: <value> } instead of failing the fork result; a
    // missing, empty or non-string ttl is still malformed.
    const forkResult = (ttl) => ({
      source_session_id: "src-1",
      session_id: "fork-1",
      message_count: 4,
      cache_inheritance: forkCacheAvailable(ttl),
    });
    const parsedTtl = (ttl) => {
      const result = MeerkatClient.parseSessionForkResult(forkResult(ttl));
      assert.equal(result.cacheInheritance.status, "available");
      return result.cacheInheritance.forkPoint.authoredCacheBreakpoint.ttl;
    };
    assert.equal(parsedTtl("twelve_hours"), "twelve_hours");
    assert.equal(parsedTtl("thirty_minutes"), "thirty_minutes");
    assert.deepEqual(parsedTtl("forty_eight_hours"), { unknown: "forty_eight_hours" });
    for (const malformed of [12, "", null]) {
      assert.throws(
        () => MeerkatClient.parseSessionForkResult(forkResult(malformed)),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
        JSON.stringify(malformed),
      );
    }
  });

  it("throws INVALID_RESPONSE when cache_inheritance is missing", () => {
    assert.throws(
      () =>
        MeerkatClient.parseSessionForkResult({
          source_session_id: "src-1",
          session_id: "fork-1",
          message_count: 3,
        }),
      (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });

  for (const cacheInheritance of [
    null,
    [],
    "available",
    { status: "unknown" },
    { status: "available", fork_point: {} },
    { status: "unavailable", message_count: 3, reason: "unknown" },
  ]) {
    it(`throws INVALID_RESPONSE for malformed cache_inheritance ${JSON.stringify(cacheInheritance)}`, () => {
      assert.throws(
        () =>
          MeerkatClient.parseSessionForkResult({
            source_session_id: "src-1",
            session_id: "fork-1",
            message_count: 3,
            cache_inheritance: cacheInheritance,
          }),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    });
  }

  it("throws INVALID_RESPONSE when session_id is missing instead of fabricating an empty handle", () => {
    assert.throws(
      () =>
        MeerkatClient.parseSessionForkResult({
          source_session_id: "src-1",
          message_count: 4,
        }),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        /session_id/.test(error.message),
    );
  });

  it("throws INVALID_RESPONSE when message_count is malformed instead of coercing to zero", () => {
    assert.throws(
      () =>
        MeerkatClient.parseSessionForkResult({
          source_session_id: "src-1",
          session_id: "fork-1",
          message_count: "many",
        }),
      (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });
});

describe("Session history parse boundary (row 192)", () => {
  it("throws INVALID_RESPONSE when session_id is missing instead of returning an empty transcript", () => {
    assert.throws(
      () =>
        MeerkatClient.parseSessionHistory({
          message_count: 0,
          offset: 0,
          has_more: false,
          messages: [],
        }),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        /session_id/.test(error.message),
    );
  });

  it("throws INVALID_RESPONSE when message_count is malformed instead of coercing to zero", () => {
    assert.throws(
      () =>
        MeerkatClient.parseSessionHistory({
          session_id: "s1",
          message_count: null,
          offset: 0,
          has_more: false,
          messages: [],
        }),
      (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });

  it("throws INVALID_RESPONSE for transcript revisions missing required fields", () => {
    assert.throws(
      () =>
        MeerkatClient.parseSessionTranscriptRevision({
          session_id: "s1",
          // revision/head_revision/message_count missing
          offset: 0,
          has_more: false,
          messages: [],
        }),
      (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });
});

describe("Capability status parse boundary (row 161)", () => {
  it("parses a bare-string capability status", () => {
    const cap = MeerkatClient.parseWireCapabilityEntry({
      id: "memory",
      description: "Semantic memory",
      status: "Available",
    });
    assert.deepEqual(cap, {
      id: "memory",
      description: "Semantic memory",
      status: "Available",
    });
  });

  it("parses an externally-tagged capability status object without fabricating 'Unknown'", () => {
    const cap = MeerkatClient.parseWireCapabilityEntry({
      id: "memory",
      description: "Semantic memory",
      status: { DisabledByPolicy: { description: "blocked" } },
    });
    assert.equal(cap.status, "DisabledByPolicy");
  });

  it("throws INVALID_RESPONSE on a missing capability status instead of coalescing to 'Available'/'Unknown'", () => {
    assert.throws(
      () =>
        MeerkatClient.parseWireCapabilityEntry({
          id: "memory",
          description: "Semantic memory",
          // status absent
        }),
      (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });

  it("throws INVALID_RESPONSE on an unparseable (numeric) capability status", () => {
    assert.throws(
      () =>
        MeerkatClient.parseWireCapabilityEntry({
          id: "memory",
          description: "Semantic memory",
          status: 7,
        }),
      (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
    );
  });

  it("throws INVALID_RESPONSE on a missing capability id instead of coercing to ''", () => {
    assert.throws(
      () =>
        MeerkatClient.parseWireCapabilityEntry({
          description: "Semantic memory",
          status: "Available",
        }),
      (error) =>
        error instanceof MeerkatError &&
        error.code === "INVALID_RESPONSE" &&
        /id/.test(error.message),
    );
  });
});

describe("Transport corrupted-frame fault (row 246)", () => {
  /** A stand-in child process that exits when it is signalled, as a real one does. */
  function exitingChild(onKill = () => {}) {
    const child = Object.assign(new EventEmitter(), {
      stdin: { write: () => {}, end: () => {}, destroy: () => {} },
      exitCode: null,
      signalCode: null,
      kill(signal = "SIGTERM") {
        onKill(signal);
        child.signalCode = signal;
        child.emit("exit", null, signal);
        return true;
      },
    });
    return child;
  }

  it("surfaces a typed PROTOCOL_ERROR to pending callers instead of silently dropping a corrupted frame", async () => {
    const client = new MeerkatClient();
    client.process = exitingChild();

    // Register a pending request through the real request bookkeeping.
    const pending = client.registerRequest(client.requestId + 1);

    // Feed a corrupted (non-JSON) frame into the read loop.
    client.handleLine("this is not json{");

    await assert.rejects(
      () => pending,
      (error) => error instanceof MeerkatError && error.code === "PROTOCOL_ERROR",
    );
  });

  it("marks the client unusable after transport corruption: later calls reject with the recorded fault, process is torn down", async () => {
    let killed = false;
    const client = new MeerkatClient();
    client.process = exitingChild(() => {
      killed = true;
    });

    client.handleLine("this is not json{");

    // The condemned process must be torn down, not left writable.
    assert.equal(killed, true);
    assert.equal(client.process, null);

    // A later SDK call must reject immediately with the recorded typed fault —
    // never NOT_CONNECTED ambiguity, never a write into the dead stream.
    await assert.rejects(
      async () => client.request("ping", {}),
      (error) => error instanceof MeerkatError && error.code === "PROTOCOL_ERROR",
    );
  });
});

describe("Callback tool result content type (row 55)", () => {
  it("delivers a multimodal block array to the runtime as blocks rather than a stringified blob", async () => {
    const client = new MeerkatClient();
    const blocks = [
      { type: "text", text: "see image" },
      { type: "image", media_type: "image/png", source: "blob", blob_id: "blob_1" },
    ];
    // Register the tool before attaching a process so the eager
    // `tools/register` round-trip is skipped and only the callback response
    // write is captured below.
    client.registerTool("render", "Render", { type: "object" }, async () => blocks);

    const writes = [];
    client.process = { stdin: { write: (line) => writes.push(line) } };

    client.handleLine(
      JSON.stringify({
        jsonrpc: "2.0",
        id: 42,
        method: "tool/execute",
        params: { name: "render", arguments: {} },
      }),
    );

    // Allow the handler promise + writeCallbackResponse microtask to settle.
    await new Promise((resolve) => setImmediate(resolve));

    assert.equal(writes.length, 1);
    const response = JSON.parse(writes[0]);
    assert.equal(response.id, 42);
    assert.equal(response.result.is_error, false);
    assert.deepEqual(response.result.content, blocks);
  });
});

describe("Session transcript fail-closed parsing", () => {
  it("rejects messages missing identity facts instead of fabricating them", () => {
    // Missing role.
    assert.throws(
      () => MeerkatClient.parseSessionMessage({ content: "no role" }),
      /missing role/,
    );
    // Missing created_at (required on every WireSessionMessage variant).
    assert.throws(
      () => MeerkatClient.parseSessionMessage({ role: "user", content: "x" }),
      /missing created_at/,
    );
    // Tool result missing tool_use_id.
    assert.throws(
      () =>
        MeerkatClient.parseSessionMessage({
          role: "tool_results",
          created_at: "2026-05-26T10:00:00Z",
          results: [{ content: "missing tool_use_id" }],
        }),
      /missing tool_use_id/,
    );
    // Tool result missing mandatory content — must not be coalesced into
    // an empty transcript string.
    assert.throws(
      () =>
        MeerkatClient.parseSessionMessage({
          role: "tool_results",
          created_at: "2026-05-26T10:00:00Z",
          results: [{ tool_use_id: "tc_1", is_error: false }],
        }),
      /missing content/,
    );
    // Present-but-non-list blocks.
    assert.throws(
      () =>
        MeerkatClient.parseSessionMessage({
          role: "block_assistant",
          created_at: "2026-01-01T00:00:00Z",
          created_at: "2026-05-26T10:00:00Z",
          blocks: "not-a-list",
        }),
      /blocks must be a list/,
    );
    // Block missing block_type.
    assert.throws(
      () =>
        MeerkatClient.parseSessionMessage({
          role: "block_assistant",
          created_at: "2026-01-01T00:00:00Z",
          created_at: "2026-05-26T10:00:00Z",
          blocks: [{ data: { text: "missing block_type" } }],
        }),
      /missing block_type/,
    );
  });

  it("rejects transcript rewrite results missing identity facts", () => {
    assert.throws(
      () =>
        MeerkatClient.parseSessionTranscriptRewriteResult({
          revision: "r2",
          parent_revision: "r1",
          message_count: 1,
          commit: {},
        }),
      /missing session_id/,
    );
    assert.throws(
      () =>
        MeerkatClient.parseSessionTranscriptRewriteResult({
          session_id: "s1",
          revision: "r2",
          parent_revision: "r1",
          message_count: 1,
        }),
      /commit must be an object/,
    );
  });
});


describe("operation observation wire compatibility", () => {
  it("preserves infrastructure provider kind and ordinary retryable control", () => {
    for (const [kind, retryability] of [
      ["operation_observation_unavailable", "non_retryable"],
      ["operation_authorization_unavailable", "non_retryable"],
      ["operation_refused", "non_retryable"],
      ["server_overloaded", "retryable"],
    ]) {
      const event = parseEvent({
        type: "run_failed",
        session_id: "s1",
        terminal_cause_kind: "llm_failure",
        error_report: {
          class: "llm",
          message: "diagnostic",
          reason: {
            reason_type: "llm_provider_error",
            provider_error_kind: kind,
            provider_error_retryability: retryability,
            provider_error: null,
          },
        },
      });
      assert.equal(event.type, "run_failed");
      assert.equal(event.errorReport.reason.providerErrorKind, kind);
      assert.equal(event.errorReport.reason.providerErrorRetryability, retryability);
      assert.equal(event.errorReport.reason.providerError, null);
    }
  });

  it("retains the declared safe diagnostic and continues parsing ordinary events", () => {
    const raw = {
      type: "operation_observation_failed",
      operation_id: "01900000-0000-7000-8000-000000000001",
      phase: "outcome",
    };
    // Existing known/raw-event projection is sufficient; a new high-level
    // class must not be necessary to read this nonterminal diagnostic.
    assert.deepEqual(parseEvent(raw), raw);
    const control = parseEvent({ type: "text_delta", delta: "continued" });
    assert.equal(control.type, "text_delta");
    assert.equal(control.delta, "continued");
  });
});

it("a request bound notice is schema-known and keeps its whole payload", () => {
  const raw = {
    type: "tool_results_bounded_for_request",
    run_id: "01900000-0000-7000-8000-000000000002",
    results: [
      { tool_use_id: "tc_1", tool_name: "list_records", kept_bytes: 87939, total_bytes: 400000 },
    ],
    axis: "context_window",
  };
  // In the generated inventory, without a handwritten parser case: the
  // raw-preserving UnknownEvent path keeps every field of the notice.
  assert.deepEqual(parseEvent(JSON.parse(JSON.stringify(raw))), raw);
  const control = parseEvent({ type: "text_delta", delta: "continued" });
  assert.equal(control.type, "text_delta");
  assert.equal(control.delta, "continued");
});

it("a requested compaction's skip is schema-known and keeps its whole payload", () => {
  const raw = {
    type: "requested_compaction_skipped",
    run_id: "01900000-0000-7000-8000-000000000003",
    reason: "nothing_to_fold",
  };
  // In the generated inventory, without a handwritten parser case: the
  // raw-preserving UnknownEvent path keeps every field of the event.
  assert.deepEqual(parseEvent(JSON.parse(JSON.stringify(raw))), raw);
  const control = parseEvent({ type: "text_delta", delta: "continued" });
  assert.equal(control.type, "text_delta");
  assert.equal(control.delta, "continued");
});

it("availability wire retains ordered typed settlement companions through raw callback events", () => {
  const settlements = [
    { admission_source: "configured_gate", effect_kind: "tool_dispatch", physical_outcome: "failed", failure_kind: "operation_authorization_unavailable" },
    { admission_source: "authorization_audit", effect_kind: "tool_dispatch", physical_outcome: "committed", failure_kind: "operation_observation_unavailable" },
    { admission_source: "context_gate", effect_kind: "tool_dispatch", physical_outcome: "unknown", failure_kind: "authorization_refused" },
  ];
  const raw = {
    type: "interaction_callback_pending", interaction_id: "interaction-1", tool_name: "read_record", args: {},
    pending_tool_calls: [{ tool_use_id: "ordered-wire", tool_name: "read_record", args: {}, settlement_failures: settlements }],
  };
  const event = parseEvent(JSON.parse(JSON.stringify(raw)));
  assert.deepEqual(event, raw);
  assert.deepEqual(event.pending_tool_calls[0].settlement_failures, settlements);
});


function settlementHistoryWireRow() {
  return {
    role: "tool_results", created_at: "2026-10-01T12:00:00Z",
    results: [{
      tool_use_id: "observed-effect", content: "physical result retained", is_error: false,
      settlement_failures: [
        { admission_source: "configured_gate", effect_kind: "tool_dispatch", physical_outcome: "failed", failure_kind: "operation_authorization_unavailable" },
        { admission_source: "authorization_audit", effect_kind: "tool_dispatch", physical_outcome: "committed", failure_kind: "operation_observation_unavailable" },
        { admission_source: "context_gate", effect_kind: "tool_dispatch", physical_outcome: "unknown", failure_kind: "authorization_refused" },
      ],
    }],
  };
}

describe("settlement history preservation", () => {
  it("exposes ordered companions on the public decoded result", () => {
    const row = settlementHistoryWireRow();
    const result = MeerkatClient.parseSessionMessage(row).results[0];
    assert.deepEqual(result.settlementFailures, row.results[0].settlement_failures);
    assert.equal(result.content, "physical result retained");
    assert.equal(result.isError, false);
  });

  it("retains observed settlement facts when rewriting decoded history", () => {
    const row = settlementHistoryWireRow();
    const message = MeerkatClient.parseSessionMessage(row);
    assert.deepEqual(MeerkatClient.serializeTranscriptRewriteMessage(message), row);
  });

  it("keeps a legacy result without settlement facts compatible", () => {
    const row = settlementHistoryWireRow();
    delete row.results[0].settlement_failures;
    const message = MeerkatClient.parseSessionMessage(row);
    assert.equal((message.results[0].settlementFailures ?? []).length, 0);
    assert.deepEqual(MeerkatClient.serializeTranscriptRewriteMessage(message), row);
  });
});

function settlementHistoryKnownCompanion() {
  // Existing generated values isolate strict decoding from pending generation.
  return {
    admission_source: "configured_gate", effect_kind: "tool_dispatch",
    physical_outcome: "committed", failure_kind: "operation_observation_unavailable",
  };
}

function settlementHistoryMalformedCases() {
  const cases = [
    ["null vector", null], ["object vector", {}], ["string vector", "not-a-vector"],
    ["null entry", [null]], ["array entry", [[]]], ["boolean entry", [false]],
  ];
  for (const field of Object.keys(settlementHistoryKnownCompanion())) {
    const missing = settlementHistoryKnownCompanion();
    delete missing[field];
    cases.push([`missing ${field}`, [missing]]);
    cases.push([`non-string ${field}`, [{ ...settlementHistoryKnownCompanion(), [field]: false }]]);
    cases.push([`unknown ${field}`, [{ ...settlementHistoryKnownCompanion(), [field]: "not_a_canonical_value" }]]);
  }
  cases.push(["unknown record field", [{ ...settlementHistoryKnownCompanion(), invented_authority: true }]]);
  cases.push(["malformed after valid prefix", [settlementHistoryKnownCompanion(), null]]);
  return cases;
}

describe("settlement history strict validation", () => {
  for (const [name, malformed] of settlementHistoryMalformedCases()) {
    it(`rejects ${name}`, () => {
      const row = settlementHistoryWireRow();
      row.results[0].settlement_failures = malformed;
      assert.throws(
        () => MeerkatClient.parseSessionMessage(row),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    });
  }

  it("preserves known order and duplicates through rewrite", () => {
    const first = settlementHistoryKnownCompanion();
    const second = { ...first, physical_outcome: "unknown", failure_kind: "authorization_refused" };
    const companions = [first, second, { ...first }];
    const row = settlementHistoryWireRow();
    row.results[0].settlement_failures = companions;
    const message = MeerkatClient.parseSessionMessage(row);
    assert.deepEqual(message.results[0].settlementFailures, companions);
    assert.deepEqual(MeerkatClient.serializeTranscriptRewriteMessage(message), row);
  });

  it("keeps an explicit empty vector empty", () => {
    const row = settlementHistoryWireRow();
    row.results[0].settlement_failures = [];
    const message = MeerkatClient.parseSessionMessage(row);
    assert.equal((message.results[0].settlementFailures ?? []).length, 0);
    const rewritten = MeerkatClient.serializeTranscriptRewriteMessage(message);
    assert.deepEqual(rewritten.results[0].settlement_failures ?? [], []);
    assert.equal(rewritten.results[0].content, "physical result retained");
    assert.equal(rewritten.results[0].is_error, false);
  });
});

// ---------------------------------------------------------------------------
// Turn tool-choice plan reaches the wire on every turn path
// ---------------------------------------------------------------------------

describe("turn tool-choice plan", () => {
  const plan = [
    { mode: "tool", name: "deny_action" },
    { mode: "required" },
    { mode: "auto" },
  ];
  const overlay = { allowedTools: ["read"], toolChoicePlan: plan };
  const runResult = {
    session_id: "s1",
    text: "ok",
    turns: 1,
    tool_calls: 0,
    usage: { input_tokens: 1, output_tokens: 1 },
  };

  it("serializes tool_choice_plan on the normal and streaming turn payloads", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return runResult;
    };
    const writes = [];
    client.process = { stdin: { write: (data) => writes.push(data) } };
    client.registerRequest = async () => runResult;

    await client._startTurn("s1", "go", { turnToolOverlay: overlay });
    client._startTurnStreaming("s1", "go", { turnToolOverlay: overlay });

    const expected = {
      allowed_tools: ["read"],
      blocked_tools: undefined,
      tool_choice_plan: plan,
    };
    assert.equal(calls[0].method, "turn/start");
    assert.deepEqual(calls[0].params.turn_tool_overlay, expected);
    const streamed = JSON.parse(writes[0]);
    assert.equal(streamed.method, "turn/start");
    assert.deepEqual(streamed.params.turn_tool_overlay, {
      allowed_tools: ["read"],
      tool_choice_plan: plan,
    });
  });

  it("serializes tool_choice_plan on the mob turn payload", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return { mob_id: "mob-1", agent_identity: "worker-1", status: "accepted" };
    };
    await client.mobTurnStart("mob-1", "worker-1", "go", { turnToolOverlay: overlay });
    assert.equal(calls[0].method, "mob/turn_start");
    assert.deepEqual(
      JSON.parse(JSON.stringify(calls[0].params.turn_tool_overlay)),
      { allowed_tools: ["read"], tool_choice_plan: plan },
    );
  });

  it("keeps an overlay without a plan unchanged on the wire", async () => {
    const client = new MeerkatClient();
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return runResult;
    };
    await client._startTurn("s1", "go", {
      turnToolOverlay: { allowedTools: ["read"], blockedTools: [] },
    });
    assert.deepEqual(calls[0].params.turn_tool_overlay, {
      allowed_tools: ["read"],
      blocked_tools: [],
    });
    assert.equal("tool_choice_plan" in calls[0].params.turn_tool_overlay, false);
  });
});


it("hook launch refusal raw events retain every cause and exact call ID", () => {
  for (const refusal of [
    "invalid_requirement", "invalid_launch", "unsupported_requirement",
    "backend_unavailable", "preparation_failed", "untrusted_configuration_source",
  ]) {
    const raw = {
      type: "hook_launch_refused", hook_id: "hook-1",
      point: "pre_tool_execution", tool_use_id: "  call-1  ",
      reason: { reason_code: "confinement_refused", refusal },
    };
    assert.deepEqual(parseEvent(raw), raw);
    assert.equal(parseEvent({ type: "text_delta", delta: "continued" }).delta, "continued");
  }
});

it("hook failed canonical reason is not a malformed event", () => {
  const reason = { reason_code: "execution_failed", message: "process exited" };
  const event = parseEvent({
    type: "hook_failed", hook_id: "hook-1", point: "post_tool_execution", reason,
  });
  assert.equal(event.type, "hook_failed");
  assert.deepEqual(event.reason, reason);
});


it("hook failed preserves all canonical reason variants", () => {
  const reasons = [
    { reason_code: "timeout", timeout_ms: 10 },
    { reason_code: "config_invalid", message: "invalid config" },
    { reason_code: "observe_only_violation" },
    ...["invalid_requirement", "invalid_launch", "unsupported_requirement", "backend_unavailable", "preparation_failed",
      "untrusted_configuration_source"]
      .map(refusal => ({ reason_code: "confinement_refused", refusal })),
  ];
  for (const reason of reasons) {
    const event = parseEvent({ type: "hook_failed", hook_id: "hook-1", point: "post_tool_execution", reason });
    assert.equal(event.type, "hook_failed");
    assert.deepEqual(event.reason, reason);
    assert.equal(typeof event.error, "string");
  }
});

it("hook failed malformed reasons do not fall back to legacy strings", () => {
  for (const reason of [null, {}, { reason_code: 7 }, { reason_code: "confinement_refused" }, { reason_code: "confinement_refused", refusal: null }, { reason_code: "execution_failed" }, { reason_code: "execution_failed", message: {} }, { reason_code: "timeout", timeout_ms: -1 }]) {
    const raw = { type: "hook_failed", hook_id: "hook-1", point: "post_tool_execution", reason, error: "legacy diagnostic" };
    const event = parseEvent(raw);
    assert.equal(event.type, "malformed_event");
    assert.deepEqual(event.raw, raw);
  }
});

it("hook failed legacy string wire remains compatible", () => {
  const event = parseEvent({ type: "hook_failed", hook_id: "hook-1", point: "post_tool_execution", error: "legacy diagnostic" });
  assert.equal(event.type, "hook_failed");
  assert.equal(event.error, "legacy diagnostic");
  assert.equal(event.reason, undefined);
});

it("native refusal terminal kinds remain valid settlement companions", () => {
  for (const failure_kind of ["confinement_refused", "hook_denied", "outcome_uncertain"]) {
    const row = settlementHistoryWireRow();
    row.results[0].settlement_failures = [{ admission_source: "configured_gate", effect_kind: "tool_dispatch", physical_outcome: "failed", failure_kind }];
    const event = MeerkatClient.parseSessionMessage(row).results[0];
    assert.deepEqual(event.settlementFailures, row.results[0].settlement_failures);
  }
});


it("hook failed preserves unknown future reason codes", () => {
  for (const code of ["future_guard_busy", "unknown"]) {
    const reason = {
      reason_code: code, retry_after_ms: 23,
      details: { owner: "future-native-owner", token: null, stages: ["prepared"] },
    };
    const raw = {
      type: "hook_failed", hook_id: "  hook-future  ", point: "post_tool_execution",
      reason, error: "permission denied by legacy string",
    };
    const event = parseEvent(raw);
    assert.equal(event.type, "hook_failed");
    assert.equal(event.hookId, raw.hook_id);
    assert.equal(event.point, raw.point);
    assert.deepEqual(event.reason, { reason_code: "unknown", rawReasonCode: code, raw: reason });
    assert.equal(event.error, "unknown hook failure");
    assert.equal(parseEvent({ type: "text_delta", delta: "continued after future reason" }).delta, "continued after future reason");
  }
});

it("hook failed preserves unknown future confinement causes", () => {
  for (const refusal of ["future_backend_busy", "constructor", "__proto__"]) {
    const reason = {
      reason_code: "confinement_refused", refusal,
      detail: { generation: 9, resource: null },
    };
    const raw = {
      type: "hook_failed", hook_id: "  hook-future  ", point: "post_tool_execution",
      reason, error: "permission denied by legacy string",
    };
    const event = parseEvent(raw);
    assert.equal(event.type, "hook_failed");
    assert.deepEqual(event.reason, { reason_code: "unknown", rawReasonCode: "confinement_refused", raw: reason });
    assert.equal(event.error, "unknown hook failure");
    assert.equal(parseEvent({ type: "text_delta", delta: "continued after future cause" }).delta, "continued after future cause");
  }
});

it("hook failed displays each known confinement cause exactly", () => {
  const messages = {
    invalid_requirement: "invalid execution confinement requirement",
    invalid_launch: "invalid confined process launch",
    unsupported_requirement: "required execution confinement is unsupported by this backend",
    backend_unavailable: "required execution confinement backend is unavailable",
    preparation_failed: "confined process preparation failed",
    untrusted_configuration_source: "launch configuration comes from a source the host does not trust",
  };
  for (const [refusal, message] of Object.entries(messages)) {
    const reason = { reason_code: "confinement_refused", refusal };
    const event = parseEvent({ type: "hook_failed", hook_id: "hook-1", point: "post_tool_execution", reason });
    assert.equal(event.type, "hook_failed");
    assert.deepEqual(event.reason, reason);
    assert.equal(event.error, message);
  }
});


it("hook denied preserves payload presence including explicit null", () => {
  const wire = {
    type: "hook_denied", hook_id: "hook-1", point: "pre_tool_execution",
    reason_code: "policy_violation", message: "blocked by hook",
  };
  const absent = parseEvent(wire);
  assert.equal(absent.type, "hook_denied");
  assert.equal(Object.hasOwn(absent, "payload"), false);

  const present = parseEvent({ ...wire, payload: null });
  assert.equal(present.type, "hook_denied");
  assert.equal(Object.hasOwn(present, "payload"), true);
  assert.equal(present.payload, null);
});


it("hook failed displays every remaining known reason exactly", () => {
  for (const [reason, display] of [
    [{ reason_code: "timeout", timeout_ms: 23 }, "hook timed out after 23ms"],
    [{ reason_code: "execution_failed", message: "process exited" }, "process exited"],
    [{ reason_code: "config_invalid", message: "invalid config" }, "invalid config"],
    [{ reason_code: "observe_only_violation" }, "background hooks are observe-only"],
  ]) {
    const event = parseEvent({ type: "hook_failed", hook_id: "hook-1", point: "post_tool_execution", reason });
    assert.equal(event.type, "hook_failed");
    assert.deepEqual(event.reason, reason);
    assert.equal(event.error, display);
  }
});

describe("Compaction summary source", () => {
  const base = {
    type: "compaction_completed",
    summary_tokens: 7,
    messages_before: 40,
    messages_after: 3,
  };

  it("parses the typed summary source and keeps legacy events without one", () => {
    const legacy = parseEvent(base);
    assert.equal(legacy.type, "compaction_completed");
    assert.equal("summarySource" in legacy, false);

    const trimmed = parseEvent({
      ...base,
      summary_source: {
        kind: "provider_call",
        source_bound: { kind: "trimmed", through: "tool_results" },
      },
    });
    assert.deepEqual(trimmed.summarySource, {
      kind: "provider_call",
      sourceBound: { kind: "trimmed", through: "tool_results" },
    });

    const requestsOnly = parseEvent({
      ...base,
      summary_source: {
        kind: "provider_call",
        source_bound: { kind: "requests_only", kept: 3, of: 40 },
      },
    });
    assert.deepEqual(requestsOnly.summarySource.sourceBound, {
      kind: "requests_only",
      kept: 3,
      of: 40,
    });

    const curator = parseEvent({ ...base, summary_source: { kind: "host_curator" } });
    assert.deepEqual(curator.summarySource, { kind: "host_curator" });
  });

  it("keeps kinds this SDK does not know as unknown with the wire object", () => {
    const futureSource = { kind: "future_author", detail: 1 };
    assert.deepEqual(parseEvent({ ...base, summary_source: futureSource }).summarySource, {
      kind: "unknown",
      rawKind: "future_author",
      raw: futureSource,
    });

    const futureBound = { kind: "sampled", ratio: 2 };
    assert.deepEqual(
      parseEvent({
        ...base,
        summary_source: { kind: "provider_call", source_bound: futureBound },
      }).summarySource.sourceBound,
      { kind: "unknown", rawKind: "sampled", raw: futureBound },
    );

    const futureStage = { kind: "trimmed", through: "attachments" };
    assert.deepEqual(
      parseEvent({
        ...base,
        summary_source: { kind: "provider_call", source_bound: futureStage },
      }).summarySource.sourceBound,
      { kind: "unknown", rawKind: "trimmed", raw: futureStage },
    );

    const malformed = parseEvent({ ...base, summary_source: "provider_call" });
    assert.equal(malformed.type, "malformed_event");
  });

  it("reads the history the rewrite left and keeps events without it", () => {
    const legacy = parseEvent(base);
    assert.equal("estimatedHistoryTokensAfter" in legacy, false);
    const explicitNull = parseEvent({ ...base, estimated_history_tokens_after: null });
    assert.equal("estimatedHistoryTokensAfter" in explicitNull, false);

    const reported = parseEvent({ ...base, estimated_history_tokens_after: 9800 });
    assert.equal(reported.estimatedHistoryTokensAfter, 9800);

    for (const malformed of ["9800", -1, true, 1.5]) {
      assert.equal(
        parseEvent({ ...base, estimated_history_tokens_after: malformed }).type,
        "malformed_event",
      );
    }
  });
});

describe("Caller idempotency keys", () => {
  const memberReceipt = (continuation) => ({
    mob_id: "mob-1",
    agent_identity: "reviewer-1",
    member_ref: makeMemberRef("mob-1", "reviewer-1"),
    handling_mode: "queue",
    ...(continuation === undefined ? {} : { continuation }),
  });

  it("passes an external event key to a 0.9.5 server", async () => {
    const client = new MeerkatClient();
    client._serverContractVersion = "0.9.5";
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return { outcome_type: "deduplicated", existing_id: "input-1" };
    };

    const outcome = await client.sendExternalEvent(
      "s1",
      "inbox.item",
      { id: 1 },
      { idempotencyKey: "item-1" },
    );

    assert.equal(outcome.outcome_type, "deduplicated");
    assert.equal(calls[0].method, "session/external_event");
    assert.equal(calls[0].params.idempotency_key, "item-1");
  });

  it("refuses a key against an older server before sending it", async () => {
    const client = new MeerkatClient();
    client._serverContractVersion = "0.9.4";
    const calls = [];
    client.request = async (method) => {
      calls.push(method);
      return {};
    };

    await assert.rejects(
      () => client.sendExternalEvent("s1", "inbox.item", {}, { idempotencyKey: "item-1" }),
      (error) =>
        error instanceof CapabilityUnavailableError &&
        error.code === "CAPABILITY_UNAVAILABLE" &&
        String(error.message).includes("0.9.5"),
    );
    await assert.rejects(
      () =>
        new Mob(client, "mob-1").member("reviewer-1").send("x", { idempotencyKey: "item-1" }),
      (error) => error instanceof CapabilityUnavailableError,
    );
    assert.deepEqual(calls, [], "a key an older server would drop is never sent");
  });

  it("sends no key and checks no contract without one", async () => {
    const client = new MeerkatClient();
    client._serverContractVersion = "0.9.4";
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return memberReceipt(undefined);
    };

    await new Mob(client, "mob-1").member("reviewer-1").send("x");
    assert.equal("idempotency_key" in calls[0].params, false);
  });

  it("parses the keyed member-send continuation", async () => {
    const client = new MeerkatClient();
    client._serverContractVersion = "0.10.0";
    const calls = [];
    client.request = async (method, params) => {
      calls.push({ method, params });
      return memberReceipt({
        delivery_id: "continuation:abc",
        committed_at_ms: 1792000000000,
        status: { state: "admitted", session_id: "s-1", input_id: "i-1" },
      });
    };

    const receipt = await new Mob(client, "mob-1")
      .member("reviewer-1")
      .send("Ingest item 1.", { idempotencyKey: "item-1" });

    assert.equal(calls[0].params.idempotency_key, "item-1");
    assert.deepEqual(receipt.continuation, {
      deliveryId: "continuation:abc",
      committedAtMs: 1792000000000,
      status: { state: "admitted", sessionId: "s-1", inputId: "i-1" },
    });
  });

  for (const [status, parsed] of [
    [{ state: "pending" }, { state: "pending" }],
    [{ state: "stranded" }, { state: "stranded" }],
    [
      { state: "refused", reason: "authority_denied" },
      { state: "refused", reason: "authority_denied" },
    ],
  ]) {
    it(`parses a ${status.state} continuation`, async () => {
      const client = new MeerkatClient();
      client._serverContractVersion = "0.9.5";
      client.request = async () =>
        memberReceipt({ delivery_id: "d", committed_at_ms: 1, status });
      const receipt = await new Mob(client, "mob-1")
        .member("reviewer-1")
        .send("x", { idempotencyKey: "item-1" });
      assert.deepEqual(receipt.continuation.status, parsed);
    });
  }

  for (const continuation of [
    undefined,
    { delivery_id: "", committed_at_ms: 1, status: { state: "pending" } },
    { delivery_id: "d", committed_at_ms: 1.5, status: { state: "pending" } },
    { delivery_id: "d", committed_at_ms: 1, status: { state: "lost" } },
    { delivery_id: "d", committed_at_ms: 1, status: { state: "admitted" } },
    { delivery_id: "d", committed_at_ms: 1, status: { state: "refused" } },
  ]) {
    it(`refuses a malformed keyed answer: ${JSON.stringify(continuation)}`, async () => {
      const client = new MeerkatClient();
      client._serverContractVersion = "0.9.5";
      client.request = async () => memberReceipt(continuation);
      await assert.rejects(
        () =>
          new Mob(client, "mob-1").member("reviewer-1").send("x", { idempotencyKey: "item-1" }),
        (error) => error instanceof MeerkatError && error.code === "INVALID_RESPONSE",
      );
    });
  }
});
