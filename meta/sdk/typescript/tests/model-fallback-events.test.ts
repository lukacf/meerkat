import { describe, it } from "node:test";
import assert from "node:assert/strict";

import {
  MODEL_FALLBACK_SKIP_REASONS,
  isModelFallbackCommitted,
  isModelFallbackEvent,
  isModelFallbackSkipped,
  isModelFallbackStaged,
  isModelFallbackTargetFailed,
  parseAgentEvent,
  parseAgentEventFromSse,
  parseMobEventFromSse,
} from "../dist/index.js";
import type {
  AgentEvent,
  ModelFallbackEvent,
  ModelFallbackSkippedEvent,
  UnknownEvent,
} from "../dist/index.js";

const retry = {
  plan: {
    attempt: 2,
    max_retries: 3,
    computed_delay_ms: 500,
    selected_delay_ms: 500,
    budget_capped: false,
    rate_limit_floor_applied: false,
  },
  failure: {
    kind: "retryable_provider_error",
    message: "Server overloaded (503)",
    provider: "anthropic",
  },
};
const primary = { provider: "anthropic", model: "claude-sonnet-4-5" };
const target = { provider: "openai", model: "gpt-5.5" };
const skipped = {
  type: "model_fallback_skipped",
  retry,
  target: { identity: target, reason: "request_unsupported", context: null },
};
const staged = { type: "model_fallback_staged", retry, previous: primary, target };
const committed = { type: "model_fallback_committed", retry, previous: primary, target };
const targetFailed = {
  type: "model_fallback_target_failed",
  previous: primary,
  target,
  error: { class: "llm", message: "Rate limited (429)" },
};
const everyGuard = [
  isModelFallbackSkipped,
  isModelFallbackStaged,
  isModelFallbackCommitted,
  isModelFallbackTargetFailed,
];
const everyEvent: ReadonlyArray<
  readonly [Record<string, unknown>, (event: AgentEvent) => boolean]
> = [
  [skipped, isModelFallbackSkipped],
  [staged, isModelFallbackStaged],
  [committed, isModelFallbackCommitted],
  [targetFailed, isModelFallbackTargetFailed],
];

describe("model-fallback events", () => {
  it("a skipped target says which model and why", () => {
    const event = parseAgentEvent(skipped);
    assert.ok(isModelFallbackSkipped(event));
    assert.equal(event.data.target.identity.provider, "openai");
    assert.equal(event.data.target.identity.model, "gpt-5.5");
    assert.equal(event.data.target.reason, "request_unsupported");
    assert.equal(event.data.retry.plan.attempt, 2);
  });

  it("a staged and a committed target name both models", () => {
    const stagedEvent = parseAgentEvent(staged);
    assert.ok(isModelFallbackStaged(stagedEvent));
    assert.equal(stagedEvent.data.previous.model, "claude-sonnet-4-5");
    assert.equal(stagedEvent.data.target.model, "gpt-5.5");

    const committedEvent = parseAgentEvent(committed);
    assert.ok(isModelFallbackCommitted(committedEvent));
    assert.equal(committedEvent.data.previous.model, "claude-sonnet-4-5");
    assert.equal(committedEvent.data.target.model, "gpt-5.5");
    assert.equal(committedEvent.data.retry.plan.attempt, 2);
  });

  it("a failed target carries its failure", () => {
    const event = parseAgentEvent(targetFailed);
    assert.ok(isModelFallbackTargetFailed(event));
    assert.equal(event.data.target.model, "gpt-5.5");
    assert.equal(event.data.error.class, "llm");
    assert.equal(event.data.error.message, "Rate limited (429)");
  });

  it("each guard takes its own event and no other", () => {
    for (const [raw, guard] of everyEvent) {
      const event = parseAgentEvent(raw);
      assert.equal(isModelFallbackEvent(event), true, String(raw.type));
      for (const other of everyGuard) {
        assert.equal(other(event), other === guard, `${String(raw.type)} under ${other.name}`);
      }
    }
    assert.equal(isModelFallbackEvent(parseAgentEvent({ type: "text_delta", delta: "x" })), false);
  });

  it("code written against UnknownEvent reads the event unchanged", () => {
    for (const [raw] of everyEvent) {
      const event = parseAgentEvent(raw);
      // The object the stream delivers is what it delivered before the
      // typed members existed: the wire type and the wire event as `data`.
      assert.deepEqual(event, { type: raw.type, data: raw });
      const unknown: UnknownEvent = event as UnknownEvent;
      assert.equal(unknown.type, raw.type);
      assert.equal(unknown.data, raw);
      assert.deepEqual(unknown.data.target, raw.target);

      // The stream wrappers carry the same event.
      const fromAgent = parseAgentEventFromSse({
        id: null,
        event: String(raw.type),
        data: JSON.stringify(raw),
      });
      assert.deepEqual(fromAgent.event, { type: raw.type, data: raw });
      const fromMob = parseMobEventFromSse({
        id: null,
        event: "message",
        data: JSON.stringify({ member_id: "member-1", payload: raw }),
      });
      assert.equal(fromMob.memberId, "member-1");
      assert.deepEqual(fromMob.event, { type: raw.type, data: raw });
    }
  });

  it("a typed member is an UnknownEvent for the compiler too", () => {
    const event = parseAgentEvent(skipped);
    assert.ok(isModelFallbackEvent(event));
    const typed: ModelFallbackEvent = event;
    const unknown: UnknownEvent = typed;
    assert.equal(unknown.type, "model_fallback_skipped");
    if (isModelFallbackSkipped(typed)) {
      const narrowed: ModelFallbackSkippedEvent = typed;
      const reason: string = narrowed.data.target.reason;
      assert.equal(reason, "request_unsupported");
    } else {
      assert.fail("the skipped event is typed as skipped");
    }
  });

  it("a skip reason from a newer server is delivered as its wire string", () => {
    const newer = structuredClone(skipped);
    newer.target.reason = "a_newer_skip_reason";
    const event = parseAgentEvent(newer);
    assert.ok(isModelFallbackSkipped(event));
    assert.equal(event.data.target.reason, "a_newer_skip_reason");
    assert.equal(
      (MODEL_FALLBACK_SKIP_REASONS as readonly string[]).includes(event.data.target.reason),
      false,
    );
  });

  it("a payload this SDK cannot type stays an unknown event", () => {
    const broken: Record<string, unknown>[] = [
      { type: "model_fallback_skipped", target: { model: "gpt-5.5", reason: "x" } },
      { type: "model_fallback_skipped", retry, target: "gpt-5.5" },
      { type: "model_fallback_skipped", retry, target: { identity: target } },
      {
        type: "model_fallback_skipped",
        target: { identity: target, reason: "request_unsupported", context: null },
      },
      { type: "model_fallback_staged", retry, target },
      { type: "model_fallback_staged", previous: primary, target },
      { type: "model_fallback_committed", retry: { plan: {} }, previous: primary, target },
      { type: "model_fallback_committed", retry, previous: primary, target: {} },
      { type: "model_fallback_target_failed", previous: primary, target },
      { type: "model_fallback_target_failed", previous: primary, target, error: "failed" },
      {
        type: "model_fallback_target_failed",
        previous: primary,
        target,
        error: { message: "no class" },
      },
    ];
    for (const raw of broken) {
      const event = parseAgentEvent(raw);
      assert.deepEqual(event, { type: raw.type, data: raw });
      assert.equal(isModelFallbackEvent(event), false, JSON.stringify(raw));
    }
  });

  it("the listed skip reasons are the eleven wire names", () => {
    assert.deepEqual(
      [...MODEL_FALLBACK_SKIP_REASONS],
      [
        "provider_boundary",
        "auth_unavailable",
        "context_fit",
        "context_unknown",
        "output_budget",
        "tool_parity",
        "modality_parity",
        "request_unsupported",
        "admission_unavailable",
        "tool_choice_unsupported",
        "reasoning_effort_unsupported",
      ],
    );
  });
});
