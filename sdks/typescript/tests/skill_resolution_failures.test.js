/**
 * A run result names the skills its session's build left out.
 *
 * A session starts although one of the skills it was asked to preload does
 * not resolve: the build leaves that skill out and the run goes on. On a call
 * that does not stream, the server's answer says which skills were left out
 * in the member `skill_resolution_failures`. On a streaming call the server
 * says it with `skill_resolution_failed` events, and the SDK fills the same
 * property from the events it saw. Either way the developer reads one place,
 * `RunResult.skillResolutionFailures`, which is absent when nothing was
 * reported.
 */

import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { MeerkatClient, parseEvent } from "../dist/index.js";
import { AsyncQueue, EventStream } from "../dist/streaming.js";

const KEY = {
  source_uuid: "dc256086-0d2f-4f61-a307-320d4148107f",
  skill_name: "field-notes",
};
const REASON = { reason_type: "not_found", key: KEY };
const FAILED_EVENT = { type: "skill_resolution_failed", skill_key: KEY, reason: REASON };
const FAILURE_MEMBER = { skill_key: KEY, reason: REASON };
const TEXT_DELTA = { type: "text_delta", delta: "Hi" };

const RUN_RESULT = {
  session_id: "s1",
  text: "Hello!",
  turns: 1,
  tool_calls: 0,
  usage: { input_tokens: 10, output_tokens: 5 },
};

/**
 * What the run result lists for the one skill that was left out. The key and
 * the reason are the ones the SDK's own event parser gives for the same raw
 * event.
 */
function leftOut() {
  const event = parseEvent({ ...FAILED_EVENT });
  assert.equal(event.type, "skill_resolution_failed");
  assert.deepEqual(event.skillKey, {
    sourceUuid: KEY.source_uuid,
    skillName: KEY.skill_name,
  });
  assert.ok(event.reason, "the event carries its reason");
  return [{ skillKey: event.skillKey, reason: event.reason }];
}

function envelope(payload, seq) {
  return {
    event_id: `00000000-0000-4000-8000-0000000000${String(seq).padStart(2, "0")}`,
    source: { type: "callback" },
    seq,
    timestamp_ms: 1,
    payload,
  };
}

/**
 * A streaming call: `before` are the events the server writes before its
 * answer, `after` the ones that arrive in the window after it. Returns the
 * events the stream yielded and the stream's result.
 */
async function streamed({ before, answer, after = [] }) {
  const queue = new AsyncQueue();
  let resolveResponse;
  const responsePromise = new Promise((resolve) => {
    resolveResponse = resolve;
  });
  const stream = new EventStream({
    sessionId: "s1",
    eventQueue: queue,
    responsePromise,
    parseResult: MeerkatClient.parseRunResult,
  });
  let seq = 0;
  for (const event of before) {
    seq += 1;
    queue.put(envelope(event, seq));
  }

  const seen = [];
  const consume = (async () => {
    for await (const event of stream) {
      seen.push(event);
    }
    return stream.result;
  })();

  await new Promise((resolve) => setTimeout(resolve, 0));
  resolveResponse(answer);
  for (const event of after) {
    seq += 1;
    queue.put(envelope(event, seq));
  }

  const result = await consume;
  return { seen, result };
}

describe("RunResult.skillResolutionFailures", () => {
  it("is filled from the answer of a call that does not stream", () => {
    const result = MeerkatClient.parseRunResult({
      ...RUN_RESULT,
      skill_resolution_failures: [FAILURE_MEMBER],
    });
    assert.equal(result.text, "Hello!");
    assert.deepEqual(result.skillResolutionFailures, leftOut());
  });

  it("is absent when the answer has no such member", () => {
    const result = MeerkatClient.parseRunResult({ ...RUN_RESULT });
    assert.equal(result.skillResolutionFailures, undefined);
  });

  it("is filled from the events a streaming call saw", async () => {
    const { seen, result } = await streamed({
      before: [FAILED_EVENT, TEXT_DELTA],
      answer: RUN_RESULT,
    });
    // The stream still yields the event itself, once.
    assert.deepEqual(
      seen.map((event) => event.type),
      ["skill_resolution_failed", "text_delta"],
    );
    assert.equal(result.text, "Hello!");
    assert.deepEqual(result.skillResolutionFailures, leftOut());
  });

  it("is filled from an event that arrives in the window after the answer", async () => {
    const { seen, result } = await streamed({
      before: [TEXT_DELTA],
      answer: RUN_RESULT,
      after: [FAILED_EVENT],
    });
    assert.deepEqual(
      seen.map((event) => event.type),
      ["text_delta", "skill_resolution_failed"],
    );
    assert.deepEqual(result.skillResolutionFailures, leftOut());
  });

  it("is absent when a streaming call saw no such event", async () => {
    const { seen, result } = await streamed({
      before: [TEXT_DELTA],
      answer: RUN_RESULT,
    });
    assert.deepEqual(
      seen.map((event) => event.type),
      ["text_delta"],
    );
    assert.equal(result.skillResolutionFailures, undefined);
  });

  it("lists a skill once when a streaming call's answer names it too", async () => {
    const { seen, result } = await streamed({
      before: [FAILED_EVENT],
      answer: { ...RUN_RESULT, skill_resolution_failures: [FAILURE_MEMBER] },
    });
    assert.deepEqual(
      seen.map((event) => event.type),
      ["skill_resolution_failed"],
    );
    assert.deepEqual(result.skillResolutionFailures, leftOut());
  });
});
