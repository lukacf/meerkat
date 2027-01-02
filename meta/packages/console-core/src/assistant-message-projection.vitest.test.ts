import { expect, test } from "vitest";
import { reconcileAssistantMessageFrames } from "./assistant-message-projection";
import type { ConsoleFrame } from "./runtime-types";

function saved(id: string, messageId: string): ConsoleFrame {
  return {
    id, event: "text_complete", sourceKind: "session_history", sessionId: "s", identity: "a",
    data: { assistant_message_id: messageId, message: { role: "block_assistant" } },
  };
}

test("unique saved messages need no cursor reads without a snapshot", () => {
  let reads = 0;
  const frames = Array.from({ length: 100 }, (_, i) => ({
    ...saved(String(i), `message-${i}`),
    get cursor() { reads++; return `console:${i}`; },
  }));
  const result = reconcileAssistantMessageFrames(frames);
  expect(reads).toBe(0);
  expect(result).not.toBe(frames);
  expect(result).toHaveLength(frames.length);
  result.forEach((frame, i) => expect(frame).toBe(frames[i]));
});

test("filter covered absences before keeping saved messages in place", () => {
  const removed = { ...saved("old", "x"), cursor: "console:9" };
  const kept = { ...saved("current", "y"), cursor: "console:10" };
  const newer = { ...saved("new", "z"), cursor: "console:12" };
  const marker: ConsoleFrame = {
    id: "snapshot", event: "assistant_history_snapshot", sessionId: "s", identity: "a",
    sourceKind: "session_history", cursor: "console:11",
    data: { session_id: "s", complete: true, observed_through: "console:10", assistant_message_ids: ["y"] },
  };
  expect(reconcileAssistantMessageFrames([removed, kept, marker, newer])).toEqual([kept, newer]);
});

test("duplicate saved rows and live overlays keep the first canonical row in each scope", () => {
  const first = saved("first", "m");
  const other = { ...first, id: "other", identity: "b" };
  const duplicate = saved("later", "m");
  const overlay = { ...first, id: "live", sourceKind: "console_event", event: "text_delta" };
  expect(reconcileAssistantMessageFrames([other, first, duplicate])).toEqual([other, first]);
  expect(reconcileAssistantMessageFrames([overlay, other, first, duplicate])).toEqual([first, other]);
});

test("an ambiguous overlay keeps its slot unless its scope has an exact match", () => {
  const a = saved("a", "m");
  const b = { ...a, id: "b", identity: "b" };
  const unknown = { ...a, id: "unknown", identity: undefined };
  const overlay = { ...unknown, id: "live", sourceKind: "console_event", event: "text_delta" };
  expect(reconcileAssistantMessageFrames([overlay, a, b])).toEqual([overlay, a, b]);
  expect(reconcileAssistantMessageFrames([overlay, a, b, unknown])).toEqual([unknown, a, b]);
});
