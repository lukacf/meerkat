import assert from "node:assert/strict";
import test from "node:test";
import {
  MODEL_FALLBACK_SKIP_REASONS,
  isModelFallbackCommitted,
  isModelFallbackEvent,
  isModelFallbackSkipped,
  isModelFallbackStaged,
  isModelFallbackTargetFailed,
  parseEvent,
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
const everyEvent = [
  [skipped, isModelFallbackSkipped],
  [staged, isModelFallbackStaged],
  [committed, isModelFallbackCommitted],
  [targetFailed, isModelFallbackTargetFailed],
];
const everyGuard = everyEvent.map(([, guard]) => guard);

test("a skipped target says which model and why", () => {
  const event = parseEvent(skipped);
  assert.equal(isModelFallbackSkipped(event), true);
  assert.equal(event.target.identity.provider, "openai");
  assert.equal(event.target.identity.model, "gpt-5.5");
  assert.equal(event.target.reason, "request_unsupported");
  assert.equal(event.retry.plan.attempt, 2);
});

test("a staged, a committed and a failed target name both models", () => {
  for (const [raw, guard] of [
    [staged, isModelFallbackStaged],
    [committed, isModelFallbackCommitted],
    [targetFailed, isModelFallbackTargetFailed],
  ]) {
    const event = parseEvent(raw);
    assert.equal(guard(event), true, raw.type);
    assert.equal(event.previous.model, "claude-sonnet-4-5", raw.type);
    assert.equal(event.target.model, "gpt-5.5", raw.type);
  }
  assert.equal(parseEvent(targetFailed).error.message, "Rate limited (429)");
});

test("each guard takes its own event and no other", () => {
  for (const [raw, guard] of everyEvent) {
    const event = parseEvent(raw);
    assert.equal(isModelFallbackEvent(event), true, raw.type);
    for (const other of everyGuard) {
      assert.equal(other(event), other === guard, `${raw.type} under ${other.name}`);
    }
  }
  const text = parseEvent({ type: "text_delta", delta: "hello" });
  assert.equal(isModelFallbackEvent(text), false);
});

test("code written against UnknownEvent reads the event unchanged", () => {
  for (const [raw] of everyEvent) {
    // The object the stream delivers is what it delivered before the typed
    // members existed: the wire event with its `type`.
    assert.deepEqual(parseEvent(raw), { type: raw.type, ...raw });
    const event = parseEvent(raw);
    assert.equal(event.type, raw.type);
    assert.deepEqual(event.target, raw.target);
    assert.deepEqual(Object.keys(event).sort(), Object.keys(raw).sort());
  }
});

test("a skip reason from a newer server is delivered as its wire string", () => {
  const newer = structuredClone(skipped);
  newer.target.reason = "a_newer_skip_reason";
  const event = parseEvent(newer);
  assert.equal(isModelFallbackSkipped(event), true);
  assert.equal(event.target.reason, "a_newer_skip_reason");
  assert.equal(MODEL_FALLBACK_SKIP_REASONS.includes(event.target.reason), false);
});

test("a payload this SDK cannot type stays an unknown event", () => {
  const broken = [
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
    { type: "model_fallback_target_failed", previous: primary, target, error: { class: "llm" } },
  ];
  for (const raw of broken) {
    const event = parseEvent(raw);
    assert.deepEqual(event, { type: raw.type, ...raw });
    assert.equal(isModelFallbackEvent(event), false, JSON.stringify(raw));
  }
});

test("the listed skip reasons are eleven distinct wire strings", () => {
  assert.equal(MODEL_FALLBACK_SKIP_REASONS.length, 11);
  assert.equal(new Set(MODEL_FALLBACK_SKIP_REASONS).size, 11);
  assert.equal(MODEL_FALLBACK_SKIP_REASONS.includes("admission_unavailable"), true);
});
