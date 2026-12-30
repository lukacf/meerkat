"use strict";
const assert = require("node:assert/strict");
const { test } = require("node:test");
const { assertCapturedSource, assertSavedTurnOnEveryRouter } = require("./stream-parity.cjs");

const source = "First  line\nSecond line  \n";
function capturedFrames() {
  const identity = { run_id: "run-a", interaction_id: "interaction-a" };
  const frame = (id, kind, payload, sourceKind = "console_event") => ({
    id, kind, source: { kind: sourceKind }, runtime_key: "runtime", identity: "router:main",
    ...identity, payload,
  });
  return [
    frame("delta-a", "text_delta", { delta: "First  line\n", identity }),
    frame("history", "text_complete", { text: source, result: source,
      message: { role: "block_assistant", identity, blocks: [{ block_type: "text", data: { text: source } }], stop_reason: "end_turn" } }, "session_history"),
    frame("delta-b", "text_delta", { delta: "Second line  \n", identity }),
    frame("text", "text_complete", { content: source, identity }),
    frame("terminal", "interaction_complete", { result: source, identity }),
  ];
}

test("stream parity accepts saved authored text before the distinct live completion", () => {
  assert.doesNotThrow(() => assertCapturedSource(capturedFrames(), source, "router"));
});

test("stream parity never substitutes history for a missing live completion or terminal", () => {
  const frames = capturedFrames();
  for (const id of ["text", "terminal"]) {
    assert.throws(() => assertCapturedSource(frames.filter(frame => frame.id !== id), source, "router"), /live .*completion/);
  }
  const forgedHistory = structuredClone(frames).filter(frame => frame.id !== "text");
  forgedHistory[1].payload.content = source;
  assert.throws(() => assertCapturedSource(forgedHistory, source, "router"), /live text completion/);
});

test("stream parity rejects changed bytes, repeated IDs and duplicate live completions", () => {
  const frames = capturedFrames();
  for (const [index, key] of [[0, "delta"], [1, "text"], [3, "content"], [4, "result"]]) {
    const changed = structuredClone(frames); changed[index].payload[key] = changed[index].payload[key].trim();
    assert.throws(() => assertCapturedSource(changed, source, "router"));
  }
  assert.throws(() => assertCapturedSource([...frames, frames[0]], source, "router"), /duplicate canonical/);
  assert.throws(() => assertCapturedSource([...frames, { ...frames[3], id: "second-live-text" }], source, "router"), /one live text completion/);
  const wrongOwner = structuredClone(frames); wrongOwner[1].payload.message.identity.run_id = "other-run";
  assert.throws(() => assertCapturedSource(wrongOwner, source, "router"), /saved message run owner/);
});

test("the owner's log keeps the first delta row, and the live completion carries the exact source", () => {
  const owner = capturedFrames().filter(frame => frame.id !== "delta-b");
  assert.doesNotThrow(() => assertCapturedSource(owner, source, "owner", { compacted: true }));
  assert.throws(() => assertCapturedSource(capturedFrames(), source, "owner", { compacted: true }), /first delta row only/);
  assert.throws(() => assertCapturedSource(owner, source, "router"), /exact delta source/);
  const changed = structuredClone(owner); changed[0].payload.delta = "Second line  \n";
  assert.throws(() => assertCapturedSource(changed, source, "owner", { compacted: true }), /kept delta row begins the source/);
  assert.throws(() => assertCapturedSource(owner.filter(frame => frame.id !== "text"), source, "owner", { compacted: true }), /live text completion/);
});

// One router's frames of a turn while its saved frames arrive: the live
// terminal, then the saved frames it has received, each a cursor and a kind.
function routerFrames(...saved) {
  return [
    { cursor: "console:354", kind: "interaction_complete", source: { kind: "console_event" } },
    ...saved.map(([cursor, kind]) => ({ cursor, kind, source: { kind: "session_history" } })),
  ];
}
const savedPrompt = ["console:356", "user_input"], savedAnswer = ["console:357", "text_complete"];

test("the freeze waits until every router holds the turn's saved prompt and answer", () => {
  // One router is ahead of the others in the saved frames: no freeze yet, and
  // the first router that lacks one is named with what it holds.
  assert.throws(() => assertSavedTurnOnEveryRouter([routerFrames(), routerFrames(savedPrompt, savedAnswer), routerFrames()]),
    /router 0 holds no saved user_input of the turn \(saved frames it holds: none\)/);
  assert.throws(() => assertSavedTurnOnEveryRouter([routerFrames(savedPrompt, savedAnswer), routerFrames(savedPrompt, savedAnswer), routerFrames(savedPrompt)]),
    /router 2 holds no saved text_complete of the turn \(saved frames it holds: console:356 user_input\)/);
  assert.doesNotThrow(() => assertSavedTurnOnEveryRouter([0, 1, 2].map(() => routerFrames(savedPrompt, savedAnswer))));
});

test("the freeze refuses a router that holds other saved frames of the turn", () => {
  const other = routerFrames(["console:358", "user_input"], ["console:359", "text_complete"]);
  assert.throws(() => assertSavedTurnOnEveryRouter([routerFrames(savedPrompt, savedAnswer), other, routerFrames(savedPrompt, savedAnswer)]),
    /router 1 holds other saved frames of the turn than router 0 \(console:358 user_input, console:359 text_complete against console:356 user_input, console:357 text_complete\)/);
});
